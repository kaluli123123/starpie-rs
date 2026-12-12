use crate::model::{Action, Config, Layer};
use egui::{Color32, Pos2, Rect, Response, Sense, Stroke, Vec2};
use std::{cell::RefCell, collections::HashMap, hash::{Hash, Hasher}, rc::Rc};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form { Original, Circle, Capsule, Hexagon }

impl Form {
    fn parse(shape: &str) -> Self {
        match shape {
            "Circle" => Self::Circle,
            "Capsule" | "RoundedCapsule" | "FloatingCapsules" | "RoundedRect" => Self::Capsule,
            "HexagonHive" => Self::Hexagon,
            _ => Self::Original,
        }
    }
}

struct Slot {
    parent: usize,
    child: Option<usize>,
    center: Vec2,
    outline: Vec<Vec2>,
    triangles: Vec<[usize; 3]>,
}

struct Geometry { slots: Vec<Slot>, radius: f32 }

thread_local! {
    static GEOMETRY: RefCell<Option<(u64, Rc<Geometry>)>> = const { RefCell::new(None) };
}

fn finite(value: f64, fallback: f32) -> f32 {
    let value = value as f32;
    if value.is_finite() { value } else { fallback }
}

fn geometry(config: &Config, layer: &Layer) -> Rc<Geometry> {
    let mut key = std::collections::hash_map::DefaultHasher::new();
    config.shape.hash(&mut key);
    config.submenu_style.hash(&mut key);
    config.enable_multi_tier.hash(&mut key);
    layer.sector_count.hash(&mut key);
    for value in [config.inner_radius, config.wheel_radius, config.sector_gap,
        config.sector_corner_radius, config.sub_wheel_outer_radius, config.sub_wheel_inner_gap,
        config.sub_wheel_corner_radius] { value.to_bits().hash(&mut key); }
    for action in &layer.actions { action.sub_actions.len().hash(&mut key); }
    let key = key.finish();
    GEOMETRY.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((previous, geometry)) = cache.as_ref() {
            if *previous == key { return Rc::clone(geometry); }
        }
        let built = Rc::new(build_geometry(config, layer));
        *cache = Some((key, Rc::clone(&built)));
        built
    })
}

fn build_geometry(config: &Config, layer: &Layer) -> Geometry {
    let mut slots = Vec::new();
    let outer = finite(config.wheel_radius, 140.0).max(1.0);
    let inner = finite(config.inner_radius, 50.0).clamp(0.1, outer - 0.1);
    let gap = finite(config.sector_gap, 4.0).max(0.0);
    let corner = finite(config.sector_corner_radius, 13.0).max(0.0);
    let form = Form::parse(&config.shape);
    let count = layer.sector_count;
    if count == 0 { return Geometry { slots, radius: outer }; }
    let step = TAU / count as f32;
    for parent in 0..count {
        let angle = parent as f32 * step - FRAC_PI_2;
        slots.push(make_slot(parent, None, form, angle, step, inner, outer, gap, corner));
        let children = if config.enable_multi_tier {
            layer.actions.get(parent).map_or(0, |action| action.sub_actions.len())
        } else { 0 };
        if children == 0 { continue; }
        let sub_gap = finite(config.sub_wheel_inner_gap, gap).max(0.0);
        let sub_inner = outer + sub_gap + 2.0;
        let sub_outer = finite(config.sub_wheel_outer_radius, outer * 1.55).max(sub_inner + 1.0);
        let sub_corner = finite(config.sub_wheel_corner_radius, corner).max(0.0);
        if config.submenu_style.eq_ignore_ascii_case("Fan") {
            let orbit = (inner + outer) * 0.5 * (sub_outer / (outer * 1.55)) + sub_gap;
            let item_radius = (outer - inner) * 0.40 * (sub_outer / (outer * 1.55)).clamp(0.5, 2.5);
            let fan_span = (step * 1.35).min(PI * 0.8);
            let child_step = fan_span / children as f32;
            for child in 0..children {
                let child_angle = angle - fan_span * 0.5 + child_step * (child as f32 + 0.5);
                let radius = orbit * 1.765_366_9;
                let half = item_radius.min(radius * (child_step * 0.5).sin().abs() * 0.94).max(0.5);
                slots.push(make_slot(parent, Some(child), form, child_angle, child_step,
                    radius - half, radius + half, sub_gap.min(half * 0.2), sub_corner));
            }
        } else {
            let child_step = step / children as f32;
            for child in 0..children {
                let child_angle = angle - step * 0.5 + child_step * (child as f32 + 0.5);
                slots.push(make_slot(parent, Some(child), form, child_angle, child_step,
                    sub_inner, sub_outer, sub_gap, sub_corner));
            }
        }
    }
    let radius = slots.iter().flat_map(|slot| &slot.outline).map(|point| point.length()).fold(outer, f32::max);
    Geometry { slots, radius }
}

fn make_slot(parent: usize, child: Option<usize>, form: Form, angle: f32, span: f32,
    inner: f32, outer: f32, gap: f32, corner: f32) -> Slot {
    let mid = (inner + outer) * 0.5;
    let center = Vec2::angled(angle) * mid;
    let radial = (outer - inner - gap).max(1.0);
    let tangent = (2.0 * mid * (span.min(PI) * 0.5).sin() - gap).max(1.0);
    let mut outline = match form {
        Form::Original => rounded_sector(angle, span, inner, outer, gap, corner),
        Form::Circle => (0..48).map(|index| center + Vec2::angled(index as f32 * TAU / 48.0)
            * (radial.min(tangent) * 0.47)).collect(),
        Form::Hexagon => {
            let radius = (radial * 0.5).min(tangent / 3.0_f32.sqrt()) * 0.95;
            let vertices: Vec<_> = (0..6).map(|index| center + Vec2::angled(angle + index as f32 * PI / 3.0) * radius).collect();
            rounded_polygon(&vertices, corner.min(radius * 0.6))
        }
        Form::Capsule => {
            let half_x = radial * 0.48;
            let half_y = (radial * 0.82).min(tangent * 0.88) * 0.5;
            let radius = half_x.min(half_y);
            let mut points = Vec::with_capacity(36);
            for (x, y, start) in [(half_x-radius, half_y-radius, 0.0),
                (-half_x+radius, half_y-radius, FRAC_PI_2),
                (-half_x+radius, -half_y+radius, PI), (half_x-radius, -half_y+radius, PI+FRAC_PI_2)] {
                for index in 0..=8 {
                    let local = Vec2::new(x, y) + Vec2::angled(start + index as f32 * FRAC_PI_2 / 8.0) * radius;
                    points.push(center + rotate(local, angle));
                }
            }
            points
        }
    };
    outline.dedup_by(|a,b| (*a - *b).length_sq() < 0.00001);
    if outline.first().zip(outline.last()).is_some_and(|(a,b)| (*a - *b).length_sq() < 0.00001) { outline.pop(); }
    let triangles = triangulate(&outline);
    Slot { parent, child, center, outline, triangles }
}

fn rotate(point: Vec2, angle: f32) -> Vec2 {
    let (sin, cos) = angle.sin_cos();
    Vec2::new(point.x * cos - point.y * sin, point.x * sin + point.y * cos)
}

fn arc(points: &mut Vec<Vec2>, radius: f32, start: f32, end: f32) {
    let count = (((end - start).abs() * radius / 4.0).ceil() as usize).clamp(2, 96);
    for index in 0..=count {
        points.push(Vec2::angled(start + (end - start) * index as f32 / count as f32) * radius);
    }
}

fn curve(points: &mut Vec<Vec2>, from: Vec2, control: Vec2, to: Vec2) {
    for index in 1..=8 {
        let t = index as f32 / 8.0;
        points.push(from * (1.0-t).powi(2) + control * (2.0*t*(1.0-t)) + to * t.powi(2));
    }
}

fn rounded_sector(angle: f32, span: f32, inner: f32, outer: f32, gap: f32, corner: f32) -> Vec<Vec2> {
    let span = (span - gap / ((inner + outer) * 0.5)).clamp(0.001, TAU - 0.001);
    let a = angle - span * 0.5;
    let b = angle + span * 0.5;
    let c = corner.min((outer-inner)*0.45).min(inner*span*0.24).max(0.0);
    let mut points = Vec::new();
    arc(&mut points, outer, a+c/outer, b-c/outer);
    curve(&mut points, Vec2::angled(b-c/outer)*outer, Vec2::angled(b)*outer, Vec2::angled(b)*(outer-c));
    points.push(Vec2::angled(b)*(inner+c));
    curve(&mut points, Vec2::angled(b)*(inner+c), Vec2::angled(b)*inner, Vec2::angled(b-c/inner)*inner);
    arc(&mut points, inner, b-c/inner, a+c/inner);
    curve(&mut points, Vec2::angled(a+c/inner)*inner, Vec2::angled(a)*inner, Vec2::angled(a)*(inner+c));
    points.push(Vec2::angled(a)*(outer-c));
    curve(&mut points, Vec2::angled(a)*(outer-c), Vec2::angled(a)*outer, Vec2::angled(a+c/outer)*outer);
    points.dedup_by(|a, b| (*a - *b).length_sq() < 0.00001);
    if points.first().zip(points.last()).is_some_and(|(a,b)| (*a - *b).length_sq() < 0.00001) { points.pop(); }
    points
}

fn rounded_polygon(vertices: &[Vec2], corner: f32) -> Vec<Vec2> {
    if corner <= 0.00001 { return vertices.to_vec(); }
    let mut points = Vec::with_capacity(vertices.len() * 9);
    for index in 0..vertices.len() {
        let point = vertices[index];
        let before = vertices[(index + vertices.len()-1) % vertices.len()];
        let after = vertices[(index+1) % vertices.len()];
        let cut = corner.min((point-before).length()*0.45).min((point-after).length()*0.45);
        let from = point + (before-point).normalized()*cut;
        let to = point + (after-point).normalized()*cut;
        points.push(from);
        curve(&mut points, from, point, to);
    }
    points
}

fn cross(a: Vec2, b: Vec2) -> f32 { a.x*b.y-a.y*b.x }

fn in_triangle(point: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let sides = [cross(b-a, point-a), cross(c-b, point-b), cross(a-c, point-c)];
    sides.iter().all(|side| *side >= -0.00001) || sides.iter().all(|side| *side <= 0.00001)
}

fn triangulate(points: &[Vec2]) -> Vec<[usize; 3]> {
    if points.len() < 3 { return Vec::new(); }
    let area: f32 = points.iter().zip(points.iter().cycle().skip(1)).take(points.len()).map(|(a,b)| cross(*a,*b)).sum();
    let orientation = area.signum();
    let mut remaining: Vec<_> = (0..points.len()).collect();
    let mut triangles = Vec::with_capacity(points.len()-2);
    while remaining.len() > 3 {
        let ear = (0..remaining.len()).find(|&index| {
            let a = remaining[(index+remaining.len()-1)%remaining.len()];
            let b = remaining[index];
            let c = remaining[(index+1)%remaining.len()];
            cross(points[b]-points[a], points[c]-points[b])*orientation > 0.000001 &&
                !remaining.iter().any(|&other| other != a && other != b && other != c && in_triangle(points[other],points[a],points[b],points[c]))
        });
        let Some(index) = ear else { break; };
        triangles.push([remaining[(index+remaining.len()-1)%remaining.len()],remaining[index],remaining[(index+1)%remaining.len()]]);
        remaining.remove(index);
    }
    if remaining.len() == 3 { triangles.push([remaining[0],remaining[1],remaining[2]]); }
    triangles
}

fn contains(slot: &Slot, point: Vec2) -> bool {
    slot.triangles.iter().any(|&[a,b,c]| in_triangle(point,slot.outline[a],slot.outline[b],slot.outline[c]))
}

pub fn hit(config: &Config, layer: &Layer, delta: Vec2) -> Option<(usize, Option<usize>)> {
    hit_for_parent(config, layer, delta, None)
}

pub fn hit_for_parent(config: &Config, layer: &Layer, delta: Vec2, parent: Option<usize>) -> Option<(usize, Option<usize>)> {
    let radius = delta.length();
    if !delta.is_finite() || radius < finite(config.core_deadzone_radius, 25.0).max(0.0) || layer.sector_count == 0 {
        return None;
    }
    if config.enable_outer_escape_cancel && radius > finite(config.outer_escape_distance, 500.0) { return None; }
    let geometry = geometry(config, layer);
    let step = TAU / layer.sector_count as f32;
    let angular = ((delta.y.atan2(delta.x)+FRAC_PI_2+step*0.5).rem_euclid(TAU)/step).floor() as usize % layer.sector_count;
    let locked_parent = parent.filter(|&index| index < layer.sector_count);
    let parent = locked_parent.unwrap_or(angular);
    if config.enable_multi_tier && (config.auto_expand_sub_rings_on_popup || radius >= finite(config.sub_wheel_trigger_distance, 100.0)) {
        let all_visible = config.auto_expand_sub_rings_on_popup && locked_parent.is_none();
        if let Some(slot) = geometry.slots.iter().rev().find(|slot| (all_visible || slot.parent == parent) && slot.child.is_some() && contains(slot,delta)) {
            return Some((slot.parent,slot.child));
        }
    }
    geometry.slots.iter().find(|slot| slot.child.is_none() && contains(slot,delta)).map(|slot| (slot.parent,None))
}

/// Includes visible fan petals, not just the configured ring radius.
pub fn outer_radius(config: &Config, layer: &Layer) -> f32 {
    geometry(config,layer).radius.max(finite(config.core_radius,30.0))
}

pub fn preview_scale(config: &Config, rect: Rect, zoom: f32) -> f32 {
    let outer = finite(config.wheel_radius,140.0).max(1.0);
    let inner = finite(config.inner_radius,50.0).max(0.0);
    let sub = finite(config.sub_wheel_outer_radius,outer*1.55).max(outer);
    let radius = if !config.enable_multi_tier { outer } else if config.submenu_style.eq_ignore_ascii_case("Fan") {
        (((inner+outer)*0.5*(sub/(outer*1.55))+finite(config.sub_wheel_inner_gap,4.0).max(0.0))*1.765_366_9
            +(outer-inner)*0.4*(sub/(outer*1.55)).clamp(0.5,2.5)).max(sub)
    } else { sub };
    let zoom = if zoom.is_finite() { zoom.max(0.01) } else { 1.0 };
    zoom * ((rect.width().min(rect.height())-16.0).max(1.0)/(radius*2.0)).min(1.0)
}

pub fn paint(ui: &mut egui::Ui, config: &Config, layer: &Layer, selected: Option<usize>, zoom: f32) -> Response {
    paint_selected(ui,config,layer,selected.map(|index| (index,None)),zoom)
}

pub fn paint_selected(ui: &mut egui::Ui, config: &Config, layer: &Layer, selected: Option<(usize, Option<usize>)>, zoom: f32) -> Response {
    let size = ui.available_size().max(Vec2::splat(100.0));
    let (rect,response) = ui.allocate_exact_size(size,Sense::click_and_drag());
    paint_at(&ui.painter_at(rect),rect.center(),config,layer,selected,preview_scale(config,rect,zoom));
    response
}

#[derive(Clone, Copy)]
struct Palette { background: Color32, border: Color32, highlight: Color32, highlight_border: Color32, text: Color32, backdrop: Color32 }

fn palette(config: &Config, child: bool) -> Palette {
    let independent = child && config.use_independent_sub_wheel_theme && config.sub_wheel_theme != "FollowPrimary";
    let dark = if independent { config.sub_wheel_theme.eq_ignore_ascii_case("Dark") } else { config.app_theme.eq_ignore_ascii_case("Dark") };
    let bg = if dark { Color32::from_rgb(27,38,45) } else { Color32::from_rgb(245,248,242) };
    let text = if dark { Color32::WHITE } else { Color32::from_rgb(36,55,44) };
    if independent {
        let custom = config.sub_wheel_theme == "Custom";
        let border = config.extras.get("SubWheelCustomSectorBorder").and_then(serde_json::Value::as_str).unwrap_or("");
        let highlight_border = config.extras.get("SubWheelCustomHighlightBorder").and_then(serde_json::Value::as_str).unwrap_or("");
        let background = if custom { color(&config.sub_wheel_custom_sector_bg,bg) } else { bg };
        return Palette {
            background,
            border: color(if custom { border } else { "" },text.gamma_multiply(0.3)),
            highlight: if custom { color(&config.sub_wheel_custom_highlight_bg,Color32::from_rgb(79,113,71)) } else { Color32::from_rgb(79,113,71) },
            highlight_border: color(if custom { highlight_border } else { "" },Color32::from_rgb(125,160,110)),
            text: crate::ui::readable_text(if custom { color(&config.sub_wheel_custom_text,text) } else { text },background,bg),
            backdrop: bg,
        };
    }
    let background = color(&config.custom_sector_bg,bg);
    Palette {
        background,
        border: color(&config.custom_sector_border,text.gamma_multiply(0.3)),
        highlight: color(&config.custom_highlight_bg,Color32::from_rgb(79,113,71)),
        highlight_border: color(&config.custom_highlight_border,Color32::from_rgb(125,160,110)),
        text: crate::ui::readable_text(color(&config.custom_text,text),background,bg),
        backdrop: bg,
    }
}

pub fn paint_at(painter: &egui::Painter, center: Pos2, config: &Config, layer: &Layer,
    selected: Option<(usize, Option<usize>)>, scale: f32) {
    if !scale.is_finite() || scale <= 0.0 { return; }
    let geometry = geometry(config,layer);
    for slot in &geometry.slots {
        let child = slot.child.is_some();
        if child && !config.auto_expand_sub_rings_on_popup && selected.map(|hit| hit.0) != Some(slot.parent) { continue; }
        let colors = palette(config,child);
        let active = selected == Some((slot.parent,slot.child));
        let fill = if active { colors.highlight } else { colors.background };
        let border = if active { colors.highlight_border } else { colors.border };
        let style = if child && config.use_independent_sub_wheel_theme && config.sub_wheel_ui_style != "FollowPrimary" {
            &config.sub_wheel_ui_style
        } else { &config.ui_style };
        let border_width = match style.as_str() { "CleanSectors" if !active => 0.0, "ClassicRing" => 1.5, _ => 1.0 };
        if active && style == "Glassmorphism" {
            painter.add(egui::Shape::closed_line(slot.outline.iter().map(|point| center+*point*scale).collect(),Stroke::new(7.0*scale,fill.gamma_multiply(0.15))));
        }
        let mut mesh = egui::Mesh::default();
        for point in &slot.outline { mesh.colored_vertex(center+*point*scale,fill); }
        for &[a,b,c] in &slot.triangles { mesh.add_triangle(a as u32,b as u32,c as u32); }
        painter.add(egui::Shape::mesh(mesh));
        if border_width > 0.0 {
            painter.add(egui::Shape::closed_line(slot.outline.iter().map(|point| center+*point*scale).collect(),Stroke::new((border_width*scale).max(0.5),border)));
        }
        let action = layer.actions.get(slot.parent).and_then(|action| match slot.child { Some(index) => action.sub_actions.get(index), None => Some(action) });
        if let Some(action) = action { paint_action(painter,center+slot.center*scale,action,config,child,colors,fill,scale); }
    }
    let colors = palette(config,false);
    if config.show_core_circle {
        let radius = finite(config.core_radius,30.0).max(0.0)*scale;
        painter.circle(center,radius,colors.background,Stroke::new(scale.max(0.5),colors.border));
        if layer.enable_center_action {
            if let Some(action) = &layer.center_action { paint_action(painter,center,action,config,false,colors,colors.background,scale); }
        } else {
            let font = finite(config.core_font_size,13.0).max(1.0)*scale;
            let subtitle = if config.show_selected_action_text {
                selected.and_then(|(parent,child)| layer.actions.get(parent).and_then(|action| child.map_or(Some(action),|index| action.sub_actions.get(index))))
                    .map(|action| action.name.as_str()).unwrap_or(&config.core_subtitle)
            } else { &config.core_subtitle };
            let offset = if subtitle.is_empty() { 0.0 } else { font*0.55 };
            painter.text(center-Vec2::new(0.0,offset),egui::Align2::CENTER_CENTER,&config.core_title,egui::FontId::proportional(font),colors.text);
            if !subtitle.is_empty() {
                let subtitle_color = crate::ui::readable_text(colors.text.gamma_multiply(0.75),colors.background,colors.backdrop);
                painter.text(center+Vec2::new(0.0,font*0.75),egui::Align2::CENTER_CENTER,subtitle,egui::FontId::proportional(font*0.72),subtitle_color);
            }
        }
    }
}

fn paint_action(painter: &egui::Painter, center: Pos2, action: &Action, config: &Config, child: bool, colors: Palette, background: Color32, scale: f32) {
    let layout = if action.layout_mode.is_empty() || action.layout_mode == "Inherit" { &config.icon_layout_mode } else { &action.layout_mode };
    let show_icon = layout != "TextOnly";
    let show_text = layout != "IconOnly" && (config.show_text || (!action.layout_mode.is_empty() && action.layout_mode != "Inherit"));
    let icon_size = finite(action.custom_icon_size.unwrap_or(if child { config.sub_wheel_icon_size } else { config.sector_icon_size }),20.0).max(1.0)*scale;
    let font_size = finite(action.custom_font_size.unwrap_or(if child { config.sub_wheel_font_size } else { config.sector_font_size }),13.0).max(1.0)*scale;
    let text = crate::ui::readable_text(color(&action.custom_text_color,colors.text),background,colors.backdrop);
    let offset = Vec2::new(finite(action.custom_text_offset_x.unwrap_or(config.sector_text_offset_x),0.0),finite(action.custom_text_offset_y.unwrap_or(config.sector_text_offset_y),0.0))*scale;
    let placement = if action.custom_text_placement.is_empty() || action.custom_text_placement == "Inherit" { &config.sector_text_placement } else { &action.custom_text_placement };
    let galley = show_text.then(|| painter.layout_no_wrap(action.name.clone(),egui::FontId::new(font_size,action_font(painter.ctx(),&action.custom_font_family)),text));
    let text_size = galley.as_ref().map_or(Vec2::ZERO,|galley| galley.size());
    let text_extent = if placement == "Left" || placement == "Right" { text_size.x } else { text_size.y };
    let distance = (icon_size+text_extent)*0.5+3.0*scale;
    let text_delta = if show_icon && show_text { match placement.as_str() {
        "Above" | "Top" => Vec2::new(0.0,-distance), "Left" => Vec2::new(-distance,0.0),
        "Right" => Vec2::new(distance,0.0), "Center" => Vec2::ZERO, _ => Vec2::new(0.0,distance),
    }} else { Vec2::ZERO };
    let icon_center = center-text_delta*0.5;
    if show_icon {
        let rect = Rect::from_center_size(icon_center,Vec2::splat(icon_size));
        match icon_texture(painter.ctx(),action,config,text,icon_size) {
            Ok(Some(texture)) => {
                let size = texture.size_vec2();
                let fitted = size*(icon_size/size.x.max(size.y).max(1.0));
                painter.image(texture.id(),Rect::from_center_size(icon_center,fitted),Rect::from_min_max(Pos2::ZERO,Pos2::new(1.0,1.0)),Color32::WHITE);
            }
            Ok(None) => {}
            Err(error) => {
                painter.text(icon_center,egui::Align2::CENTER_CENTER,"!",egui::FontId::proportional(icon_size),Color32::from_rgb(190,60,45));
                if painter.ctx().pointer_hover_pos().is_some_and(|position| rect.contains(position)) {
                    painter.text(rect.right_bottom(),egui::Align2::LEFT_TOP,error,egui::FontId::proportional(11.0),text);
                }
            }
        }
    }
    if let Some(galley) = galley {
        painter.galley(center+text_delta*0.5+offset-text_size*0.5,galley,text);
    }
}

fn action_font(ctx: &egui::Context, name: &str) -> egui::FontFamily {
    if name.is_empty() || name == "Inherit" { return egui::FontFamily::Proportional; }
    let id = egui::Id::unique(("wheel-font",name));
    if let Some(family) = ctx.data(|data| data.get_temp::<egui::FontFamily>(id)) { return family; }
    let family = egui::FontFamily::Name(name.into());
    if ctx.fonts(|fonts| fonts.definitions().families.contains_key(&family)) {
        ctx.data_mut(|data| data.insert_temp(id,family.clone()));
        return family;
    }
    static FONTS: std::sync::LazyLock<resvg::usvg::fontdb::Database> = std::sync::LazyLock::new(|| {
        let mut database = resvg::usvg::fontdb::Database::new();
        database.load_system_fonts();
        database
    });
    let database = &*FONTS;
    let face = database.query(&resvg::usvg::fontdb::Query {
        families: &[resvg::usvg::fontdb::Family::Name(name)], ..Default::default()
    });
    if let Some(font) = face.and_then(|face| database.with_face_data(face,|bytes,index| {
        let mut data = egui::FontData::from_owned(bytes.to_vec());
        data.index = index;
        data
    })) {
        ctx.add_font(egui::FontInsert::new(name,font,vec![egui::InsertFontFamily {
            family: family.clone(), priority: egui::FontPriority::Highest,
        }]));
        ctx.request_repaint();
        ctx.data_mut(|data| data.insert_temp(id,family.clone()));
        // The named font is installed at the beginning of the next egui pass.
        egui::FontFamily::Proportional
    } else {
        ctx.data_mut(|data| data.insert_temp(id,egui::FontFamily::Proportional));
        egui::FontFamily::Proportional
    }
}

#[derive(Clone)]
struct CachedIcon {
    frame: u64,
    texture: Result<Option<egui::TextureHandle>, std::sync::Arc<str>>,
}

#[derive(Clone, Default)]
struct Icons { textures: HashMap<u64, CachedIcon> }

fn icon_texture(ctx: &egui::Context, action: &Action, config: &Config, tint: Color32, size: f32) -> Result<Option<egui::TextureHandle>, std::sync::Arc<str>> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    action.custom_icon_svg.hash(&mut hasher); action.icon_key.hash(&mut hasher);
    action.inherit_app_icon_path.hash(&mut hasher);
    let vector = !action.custom_icon_svg.is_empty() || action.inherit_app_icon_path.ends_with(".svg") ||
        (action.inherit_app_icon_path.is_empty() && (builtin_icon(&action.icon_key).is_some() ||
            action.icon_key.starts_with('M') || action.icon_key.starts_with('<') || action.icon_key.ends_with(".svg")));
    let pixels = ((size*ctx.pixels_per_point()).ceil().clamp(8.0,512.0) as u32).next_power_of_two();
    if vector { tint.hash(&mut hasher); pixels.hash(&mut hasher); }
    let key = hasher.finish();
    let id = egui::Id::unique("starpie-wheel-icons");
    let frame = ctx.cumulative_frame_nr();
    let cached = ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<Icons>(id);
        if let Some(entry) = cache.textures.get_mut(&key) {
            entry.frame = frame;
            return Ok(Some(entry.texture.clone()));
        }
        if cache.textures.len() >= 256 {
            let stale = cache.textures.iter().filter(|(_,entry)| entry.frame != frame)
                .min_by_key(|(_,entry)| entry.frame).map(|(key,_)| *key);
            if let Some(key) = stale { cache.textures.remove(&key); }
            else {
                static FULL: std::sync::LazyLock<std::sync::Arc<str>> = std::sync::LazyLock::new(|| "Icon cache capacity reached (256 icons in this frame)".into());
                return Err(std::sync::Arc::clone(&FULL));
            }
        }
        Ok(None)
    })?;
    if let Some(texture) = cached { return texture; }
    // Texture creation re-enters Context; it must not run under the data write lock.
    let texture = load_icon(action,config,tint,pixels).map(|image| image.map(|image| ctx.load_texture(format!("wheel-icon-{key}"),image,egui::TextureOptions::LINEAR))).map_err(std::sync::Arc::<str>::from);
    ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<Icons>(id);
        cache.textures.insert(key,CachedIcon { frame, texture:texture.clone() });
    });
    texture
}

fn load_icon(action: &Action, config: &Config, tint: Color32, pixels: u32) -> Result<Option<egui::ColorImage>, String> {
    if !action.custom_icon_svg.trim().is_empty() { return raster_svg(&action.custom_icon_svg,tint,pixels).map(Some); }
    let source = if !action.inherit_app_icon_path.is_empty() { &action.inherit_app_icon_path } else { &action.icon_key };
    if crate::resources::is_reference(source) {
        let bytes = crate::resources::icon_bytes(config,source).map_err(|error| format!("Icon: {error}"))?;
        return icon_from_bytes(&bytes,source.ends_with(".svg"),tint,pixels).map(Some);
    }
    if !action.inherit_app_icon_path.is_empty() {
        let path = std::path::Path::new(source);
        let extension = path.extension().and_then(|value| value.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(extension.as_str(),"svg" | "png" | "jpg" | "jpeg" | "gif" | "ico" | "webp") {
            let bytes = crate::resources::read_bounded(path,4*1024*1024).map_err(|error| format!("Icon: {error}"))?;
            return icon_from_bytes(&bytes,extension == "svg",tint,pixels).map(Some);
        }
        let bitmap = crate::resources::application_icon(source).map_err(|error| format!("Icon: {error}"))?;
        return Ok(Some(egui::ColorImage::from_rgba_unmultiplied([bitmap.width as usize,bitmap.height as usize],&bitmap.rgba)));
    }
    if action.icon_key.is_empty() { return Ok(None); }
    if let Some(path) = builtin_icon(&action.icon_key) { return raster_svg(path,tint,pixels).map(Some); }
    if action.icon_key.trim_start().starts_with('<') || action.icon_key.trim_start().starts_with('M') {
        return raster_svg(&action.icon_key,tint,pixels).map(Some);
    }
    if let Some(path) = action.icon_key.strip_prefix("custom:") {
        let bytes = crate::resources::read_bounded(std::path::Path::new(path),4*1024*1024).map_err(|error| format!("Icon: {error}"))?;
        return icon_from_bytes(&bytes,path.to_ascii_lowercase().ends_with(".svg"),tint,pixels).map(Some);
    }
    Err(format!("Unknown icon: {}",action.icon_key))
}

fn icon_from_bytes(bytes: &[u8], svg: bool, tint: Color32, pixels: u32) -> Result<egui::ColorImage, String> {
    if svg { return raster_svg(std::str::from_utf8(bytes).map_err(|error| error.to_string())?,tint,pixels); }
    let image = crate::resources::decode_image(bytes).map_err(|error| format!("Icon: {error}"))?;
    Ok(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize,image.height() as usize],image.as_raw()))
}

fn raster_svg(source: &str, tint: Color32, pixels: u32) -> Result<egui::ColorImage, String> {
    if source.len() > 4*1024*1024 { return Err("SVG exceeds the size limit".into()); }
    let full = source.trim_start().starts_with('<');
    let source = if full { source.to_owned() } else {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill=\"#{:02x}{:02x}{:02x}\" fill-opacity=\"{}\" d=\"{}\"/></svg>",tint.r(),tint.g(),tint.b(),tint.a() as f32/255.0,source.replace('"',"&quot;"))
    };
    let mut options = crate::resources::svg_options();
    options.style_sheet = Some(format!("svg {{ color: #{:02x}{:02x}{:02x}; }}",tint.r(),tint.g(),tint.b()));
    let tree = resvg::usvg::Tree::from_str(&source,&options).map_err(|error| format!("SVG: {error}"))?;
    if tree.root().children().is_empty() { return Err("SVG contains no renderable paths".into()); }
    let bounds = tree.root().abs_bounding_box();
    let size = tree.size();
    let (left,top,width,height) = if full { (0.0,0.0,size.width(),size.height()) } else {
        (bounds.x(),bounds.y(),bounds.width(),bounds.height())
    };
    if width <= 0.0 || height <= 0.0 { return Err("SVG has empty bounds".into()); }
    let scale = (pixels as f32/width).min(pixels as f32/height);
    let transform = resvg::tiny_skia::Transform::from_translate((pixels as f32-width*scale)*0.5-left*scale,(pixels as f32-height*scale)*0.5-top*scale).pre_scale(scale,scale);
    let mut bitmap = resvg::tiny_skia::Pixmap::new(pixels,pixels).ok_or_else(|| "SVG bitmap allocation failed".to_owned())?;
    resvg::render(&tree,transform,&mut bitmap.as_mut());
    Ok(egui::ColorImage::from_rgba_premultiplied([pixels as usize,pixels as usize],bitmap.data()))
}

pub fn apply_theme(config: &mut Config, id: &str) {
    let (id,bg,border,highlight,text) = match id {
        "obsidian" => ("obsidian","#FF1B262D","#FF334B52","#FF4CCBB4","#FFE4F3F3"),
        "forest" => ("forest","#FFF4F7EF","#FFB6C4AD","#FF54764A","#FF263E2C"),
        "glacier" => ("glacier","#FFF0FAFD","#FFB5D9E1","#FF2383A0","#FF143B48"),
        "pixel" => ("pixel","#FFFFF9E3","#FF7C745A","#FFBC5238","#FF34352C"),
        _ => ("paper","#FFFFFDF6","#FFD5D2C5","#FFB84B38","#FF292B25"),
    };
    config.selected_art_style_id = id.into();
    config.custom_sector_bg = bg.into(); config.custom_sector_border = border.into();
    config.custom_highlight_bg = highlight.into(); config.custom_highlight_border = highlight.into(); config.custom_text = text.into();
    config.app_theme = if id == "obsidian" { "Dark" } else { "Light" }.into();
}

fn color(value: &str, fallback: Color32) -> Color32 {
    let s = value.trim().trim_start_matches('#');
    let Ok(n) = u32::from_str_radix(s,16) else { return fallback; };
    match s.len() {
        6 => Color32::from_rgb((n>>16) as u8,(n>>8) as u8,n as u8),
        8 => Color32::from_rgba_unmultiplied((n>>16) as u8,(n>>8) as u8,n as u8,(n>>24) as u8),
        _ => fallback,
    }
}

fn builtin_icon(key: &str) -> Option<&'static str> {
    match key {
        "Command" => Some("M4,3H20A2,2 0 0,1 22,5V19A2,2 0 0,1 20,21H4A2,2 0 0,1 2,19V5A2,2 0 0,1 4,3M4,5V19H20V5H4M11,17L7,13L11,9L12.4,10.4L9.8,13L12.4,15.6L11,17M15,17H18V15H15V17Z"),
        "Terminal" => Some("M20,4H4A2,2 0 0,0 2,6V18A2,2 0 0,0 4,20H20A2,2 0 0,0 22,18V6A2,2 0 0,0 20,4M20,18H4V8H20V18M6,10L10,13L6,16V10M11,16H17V14H11V16Z"),
        "RunDialog" => Some("M20,4H4A2,2 0 0,0 2,6V18A2,2 0 0,0 4,20H20A2,2 0 0,0 22,18V6A2,2 0 0,0 20,4M20,18H4V8H20V18M6,14L10,11L6,8V14M11,15H17V13H11V15Z"),
        "Copy" => Some("M19,21H8V7H19M19,5H8A2,2 0 0,0 6,7V21A2,2 0 0,0 8,23H19A2,2 0 0,0 21,21V7A2,2 0 0,0 19,5M16,1H4A2,2 0 0,0 2,3V17H4V3H16V1Z"),
        "Paste" => Some("M19,20H5V4H7V7H17V4H19M12,2A1,1 0 0,1 13,3A1,1 0 0,1 12,4A1,1 0 0,1 11,3A1,1 0 0,1 12,2M19,2H14.82C14.4,0.84 13.3,0 12,0C10.7,0 9.6,0.84 9.18,2H5A2,2 0 0,0 3,4V20A2,2 0 0,0 5,22H19A2,2 0 0,0 21,20V4A2,2 0 0,0 19,2Z"),
        "Search" => Some("M9.5,3A6.5,6.5 0 0,1 16,9.5C16,11.11 15.41,12.59 14.44,13.73L14.71,14H15.5L20.5,19L19,20.5L14,15.5V14.71L13.73,14.44C12.59,15.41 11.11,16 9.5,16A6.5,6.5 0 0,1 3,9.5A6.5,6.5 0 0,1 9.5,3M9.5,5C7,5 5,7 5,9.5C5,12 7,14 9.5,14C12,14 14,12 14,9.5C14,7 12,5 9.5,5Z"),
        "ZoomIn" => Some("M15.5,14H14.71L14.44,13.73C15.41,12.59 16,11.11 16,9.5A6.5,6.5 0 1,0 9.5,16C11.11,16 12.59,15.41 13.73,14.44L14.71,14H15.5L20.5,19L19,20.5L14,15.5M9.5,14C7,14 5,12 5,9.5C5,7 7,5 9.5,5C12,5 14,7 14,9.5C14,12 12,14 9.5,14M12,10H10V12H9V10H7V9H9V7H10V9H12V10Z"),
        "ZoomOut" => Some("M15.5,14H14.71L14.44,13.73C15.41,12.59 16,11.11 16,9.5A6.5,6.5 0 1,0 9.5,16C11.11,16 12.59,15.41 13.73,14.44L14.71,14H15.5L20.5,19L19,20.5L14,15.5M9.5,14C7,14 5,12 5,9.5C5,7 7,5 9.5,5C12,5 14,7 14,9.5C14,12 12,14 9.5,14M7,9H12V10H7V9Z"),
        "CloseWindow" | "CloseTab" => Some("M19,6.41L17.59,5L12,10.59L6.41,5L5,6.41L10.59,12L5,17.59L6.41,19L12,13.41L17.59,19L19,17.59L13.41,12L19,6.41Z"),
        "Folder" => Some("M10,4H4C2.89,4 2,4.89 2,6V18A2,2 0 0,0 4,20H20A2,2 0 0,0 22,18V8C22,6.89 21.1,6 20,6H12L10,4Z"),
        "Explorer" => Some("M19,20H5A2,2 0 0,1 3,18V6A2,2 0 0,1 5,4H10L12,6H19A2,2 0 0,1 21,8V18A2,2 0 0,1 19,20M5,8V18H19V8H5Z"),
        "NewTab" => Some("M19,13H13V19H11V13H5V11H11V5H13V11H19V13Z"),
        "Back" => Some("M20,11H7.83L13.42,5.41L12,4L4,12L12,20L13.41,18.59L7.83,13H20V11Z"),
        "Forward" => Some("M12,4L10.59,5.41L16.17,11H4V13H16.17L10.59,18.59L12,20L20,12L12,4Z"),
        "Save" => Some("M15,9H5V5H15M12,19A3,3 0 0,1 9,16A3,3 0 0,1 12,13A3,3 0 0,1 15,16A3,3 0 0,1 12,19M17,3H5C3.89,3 3,3.9 3,5V19A2,2 0 0,0 5,21H19A2,2 0 0,0 21,19V7L17,3Z"),
        "Tile" => Some("M3,3H11V11H3Z M13,3H21V11H13Z M3,13H11V21H3Z M13,13H21V21H13Z"),
        "TaskView" => Some("M4,4H10V10H4V4M14,4H20V10H14V4M4,14H10V20H4V14M14,14H20V20H14V14Z"),
        "Minimize" => Some("M20,14H4V10H20Z"),
        "Maximize" => Some("M4,4H20V20H4V4M6,6V18H18V6H6Z"),
        "Cut" => Some("M9.64,7.64C9.87,7.14 10,6.59 10,6A4,4 0 0,0 6,2A4,4 0 0,0 2,6A4,4 0 0,0 6,10C6.59,10 7.14,9.87 7.64,9.64L10,12L7.64,14.36C7.14,14.13 6.59,14 6,14A4,4 0 0,0 2,18A4,4 0 0,0 6,22A4,4 0 0,0 10,18C10,17.41 9.87,16.86 9.64,16.36L12,14L19,21H22L13.5,12.5L16.36,9.64C16.86,9.87 17.41,10 18,10A4,4 0 0,0 22,6A4,4 0 0,0 18,2A4,4 0 0,0 14,6C14,6.59 14.13,7.14 14.36,7.64L12,10L9.64,7.64M6,4A2,2 0 0,1 8,6A2,2 0 0,1 6,8A2,2 0 0,1 4,6A2,2 0 0,1 6,4M6,16A2,2 0 0,1 8,18A2,2 0 0,1 6,20A2,2 0 0,1 4,18A2,2 0 0,1 6,16M18,4A2,2 0 0,1 20,6A2,2 0 0,1 18,8A2,2 0 0,1 16,6A2,2 0 0,1 18,4Z"),
        "Undo" => Some("M12.5,8C9.85,8 7.45,8.97 5.6,10.6L2,7V16H11L7.38,12.38C8.77,11.22 10.54,10.5 12.5,10.5C16.04,10.5 19.05,12.81 20.1,16L22.47,15.22C21.08,11.03 17.15,8 12.5,8Z"),
        "Redo" => Some("M18.4,10.6C16.55,8.97 14.15,8 11.5,8C6.85,8 2.92,11.03 1.53,15.22L3.9,16C4.95,12.81 7.96,10.5 11.5,10.5C13.46,10.5 15.23,11.22 16.62,12.38L13,16H22V7L18.4,10.6Z"),
        "SnapLeft" | "SnapRight" => Some("M4,4H20A2,2 0 0,1 22,6V18A2,2 0 0,1 20,20H4A2,2 0 0,1 2,18V6A2,2 0 0,1 4,4M4,6V18H11V6H4M13,6V18H20V6H13Z"),
        "PrevDesktop" => Some("M4,2H20A2,2 0 0,1 22,4V16A2,2 0 0,1 20,18H14V20H16V22H8V20H10V18H4A2,2 0 0,1 2,16V4A2,2 0 0,1 4,2M13,6L8,10L13,14V11H17V9H13V6Z"),
        "NextDesktop" => Some("M4,2H20A2,2 0 0,1 22,4V16A2,2 0 0,1 20,18H14V20H16V22H8V20H10V18H4A2,2 0 0,1 2,16V4A2,2 0 0,1 4,2M11,6V9H7V11H11V14L16,10L11,6Z"),
        "ShowDesktop" => Some("M4,2A2,2,0,0,0,2,4V16A2,2,0,0,0,4,18H10V20H8V22H16V20H14V18H20A2,2,0,0,0,22,16V4A2,2,0,0,0,20,2H4ZM4,4H20V16H4V4Z"),
        "FullScreen" => Some("M5,5H10V7H7V10H5V5M14,5H19V10H17V7H14V5M17,14H19V19H14V17H17V14M10,17V19H5V14H7V17H10Z"),
        "Screenshot" | "Camera" => Some("M4,4H7L9,2H15L17,4H20A2,2,0,0,1,22,6V18A2,2,0,0,1,20,20H4A2,2,0,0,1,2,18V6A2,2,0,0,1,4,4ZM12,7A5,5,0,1,0,17,12A5,5,0,0,0,12,7ZM12,9A3,3,0,1,1,9,12A3,3,0,0,1,12,9Z"),
        "Refresh" => Some("M17.65,6.35C16.2,4.9 14.21,4 12,4A8,8 0 0,0 4,12A8,8 0 0,0 12,20C15.73,20 18.84,17.45 19.73,14H17.65C16.83,16.33 14.61,18 12,18A6,6 0 0,1 6,12A6,6 0 0,1 12,6C13.66,6 15.14,6.69 16.22,7.78L13,11H20V4L17.65,6.35Z"),
        "ReopenTab" => Some("M13,3A9,9 0 0,0 4,12H1L4.89,15.89L4.96,16.03L9,12H6A7,7 0 0,1 13,5A7,7 0 0,1 20,12A7,7 0 0,1 13,19C11.07,19 9.32,18.21 8.06,16.94L6.64,18.36C8.27,20 10.5,21 13,21A9,9 0 0,0 22,12A9,9 0 0,0 13,3Z"),
        "VolumeUp" => Some("M3,9V15H7L12,20V4L7,9H3ZM14,3.23V5.29C16.89,6.15 19,8.83 19,12C19,15.17 16.89,17.85 14,18.71V20.77C18.01,19.86 21,16.28 21,12C21,7.72 18.01,4.14 14,3.23ZM14,8.83V15.17C15.14,14.6 16,13.4 16,12C16,10.6 15.14,9.4 14,8.83Z"),
        "VolumeDown" => Some("M3,9V15H7L12,20V4L7,9H3ZM14,8.83V15.17C15.14,14.6 16,13.4 16,12C16,10.6 15.14,9.4 14,8.83ZM14,3.23V5.29C16.89,6.15 19,8.83 19,12C19,15.17 16.89,17.85 14,18.71V20.77C18.01,19.86 21,16.28 21,12Z"),
        "VolumeMute" => Some("M3,9V15H7L12,20V4L7,9H3ZM16.5,12L14,9.5L15.5,8L18,10.5L20.5,8L22,9.5L19.5,12L22,14.5L20.5,16L18,13.5L15.5,16L14,14.5L16.5,12Z"),
        "PlayPause" => Some("M3,5V19L11.5,12Z M13.5,5H16.5V19H13.5Z M18.5,5H21.5V19H18.5Z"),
        "NextTrack" => Some("M16,18H18V6H16M6,18L14.5,12L6,6V18Z"),
        "PrevTrack" => Some("M6,6H8V18H6M9.5,12L18,18V6L9.5,12Z"),
        "Lock" => Some("M18,8H17V6A5,5,0,0,0,7,6V8H6A2,2,0,0,0,4,10V20A2,2,0,0,0,6,22H18A2,2,0,0,0,20,20V10A2,2,0,0,0,18,8ZM9,6A3,3,0,0,1,15,6V8H9ZM18,20H6V10H18Z"),
        "Settings" => Some("M12,15.5A3.5,3.5 0 0,1 8.5,12A3.5,3.5 0 0,1 12,8.5A3.5,3.5 0 0,1 15.5,12A3.5,3.5 0 0,1 12,15.5M19.43,12.97C19.47,12.65 19.5,12.33 19.5,12C19.5,11.67 19.47,11.34 19.43,11L21.54,9.37C21.73,9.22 21.78,8.95 21.66,8.73L19.66,5.27C19.54,5.05 19.27,4.96 19.05,5.05L16.56,6.05C16.04,5.66 15.5,5.32 14.87,5.07L14.5,2.42C14.46,2.18 14.25,2 14,2H10C9.75,2 9.54,2.18 9.5,2.42L9.13,5.07C8.5,5.32 7.96,5.66 7.44,6.05L4.95,5.05C4.73,4.96 4.46,5.05 4.34,5.27L2.34,8.73C2.21,8.95 2.27,9.22 2.46,9.37L4.57,11C4.53,11.34 4.5,11.67 4.5,12C4.5,12.33 4.53,12.65 4.57,12.97L2.46,14.63C2.27,14.78 2.21,15.05 2.34,15.27L4.34,18.73C4.46,18.95 4.73,19.03 4.95,18.95L7.44,17.94C7.96,18.34 8.5,18.68 9.13,18.93L9.5,21.58C9.54,21.82 9.75,22 10,22H14C14.25,22 14.46,21.82 14.5,21.58L14.87,18.93C15.5,18.67 16.04,18.34 16.56,17.94L19.05,18.95C19.27,19.03 19.54,18.95 19.66,18.73L21.66,15.27C21.78,15.05 21.73,14.78 21.54,14.63L19.43,12.97Z"),
        "Sleep" => Some("M12.3,2A10,10 0 0,0 1.9,14.42C2.5,14.78 3.18,15 3.9,15A8.1,8.1 0 0,0 12,6.9C12,6.18 11.78,5.5 11.42,4.9A10,10 0 0,0 12.3,2Z"),
        "Restart" => Some("M12,4V1L8,5L12,9V6A6,6 0 0,1 18,12A6,6 0 0,1 12,18A6,6 0 0,1 6.34,14H4.26A8,8 0 0,0 12,20A8,8 0 0,0 20,12A8,8 0 0,0 12,4Z"),
        "Shutdown" => Some("M16.56,5.44L15.11,6.89C16.84,8.14 18,10.16 18,12.5A6,6 0 0,1 12,18.5A6,6 0 0,1 6,12.5C6,10.16 7.16,8.14 8.89,6.89L7.44,5.44C5.36,6.99 4,9.59 4,12.5A8,8 0 0,0 12,20.5A8,8 0 0,0 20,12.5C20,9.59 18.64,6.99 16.56,5.44M13,3H11V13H13V3Z"),
        "TaskManager" => Some("M19,3H5C3.89,3 3,3.89 3,5V19A2,2 0 0,0 5,21H19A2,2 0 0,0 21,19V5C21,3.89 20.1,3 19,3M19,19H5V5H19V19M7,10H9V17H7V10M11,7H13V17H11V7M15,13H17V17H15V13Z"),
        "ClipboardHistory" => Some("M19,3H14.82C14.4,1.84 13.3,1 12,1C10.7,1 9.6,1.84 9.18,3H5A2,2 0 0,0 3,5V19A2,2 0 0,0 5,21H19A2,2 0 0,0 21,19V5A2,2 0 0,0 19,3M12,3A1,1 0 0,1 13,4A1,1 0 0,1 12,5A1,1 0 0,1 11,4A1,1 0 0,1 12,3M7,7H17V9H7V7M7,11H17V13H7V11M7,15H14V17H7V15Z"),
        "Code" => Some("M14.6,16.6L19.2,12L14.6,7.4L16,6L22,12L16,18L14.6,16.6M9.4,16.6L4.8,12L9.4,7.4L8,6L2,12L8,18L9.4,16.6Z"),
        "Calculator" => Some("M19,3H5C3.9,3 3,3.9 3,5V19A2,2 0 0,0 5,21H19A2,2 0 0,0 21,19V5C21,3.9 20.1,3 19,3M19,7H5V5H19V7M7,9H9V11H7V9M11,9H13V11H11V9M15,9H17V11H15V9M7,13H9V15H7V13M11,13H13V15H11V13M15,13H17V15H15V13M7,17H9V19H7V17M11,17H13V19H11V17M15,17H17V19H15V17Z"),
        "Browser" => Some("M12,2A10,10 0 1,0 12,22A10,10 0 1,0 12,2M12,4C13,6 14,8 14,11H10C10,8 11,6 12,4M4,11A8,8 0 0,1 9,4.6C8.4,6.5 8,8.5 8,11H4M20,11H16C16,8.5 15.6,6.5 15,4.6A8,8 0 0,1 20,11M4,13H8C8,15.5 8.4,17.5 9,19.4A8,8 0 0,1 4,13M10,13H14C14,16 13,18 12,20C11,18 10,16 10,13M16,13H20A8,8 0 0,1 15,19.4C15.6,17.5 16,15.5 16,13Z"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(shape: &str, children: usize) -> (Config,Layer) {
        let mut config = Config::default();
        config.shape = shape.into(); config.enable_multi_tier = true;
        config.inner_radius = 45.0; config.wheel_radius = 140.0;
        config.sub_wheel_outer_radius = 225.0; config.sub_wheel_trigger_distance = 145.0;
        config.sub_wheel_inner_gap = 4.0; config.core_deadzone_radius = 25.0;
        config.enable_outer_escape_cancel = false;
        let mut layer = config.profiles[0].layers[0].clone();
        layer.sector_count = 8; layer.actions.resize(8,Action::default());
        for action in &mut layer.actions { action.sub_actions = vec![Action::default();children]; }
        (config,layer)
    }

    #[test]
    fn center_cardinal_and_escape_selection() {
        let (mut config,layer) = fixture("Original",0);
        assert_eq!(hit(&config,&layer,Vec2::ZERO),None);
        assert_eq!(hit(&config,&layer,Vec2::new(0.0,-90.0)),Some((0,None)));
        assert_eq!(hit(&config,&layer,Vec2::new(90.0,0.0)),Some((2,None)));
        assert_eq!(hit(&config,&layer,Vec2::new(0.0,-500.0)),None);
        config.enable_outer_escape_cancel = true; config.outer_escape_distance = 80.0;
        assert_eq!(hit(&config,&layer,Vec2::new(0.0,-90.0)),None);
        assert_eq!(hit(&config,&layer,Vec2::new(0.0,-80.0)),Some((0,None)));
        assert_eq!(hit(&config,&layer,Vec2::new(f32::NAN,0.0)),None);
    }

    #[test]
    fn empty_and_single_sector_layers_do_not_wrap_or_panic() {
        let (config,mut layer) = fixture("Original",0);
        layer.sector_count = 0;
        assert_eq!(hit(&config,&layer,Vec2::new(0.0,-90.0)),None);
        layer.sector_count = 1;
        assert_eq!(hit(&config,&layer,Vec2::new(0.0,-90.0)),Some((0,None)));
        assert_eq!(hit(&config,&layer,Vec2::new(90.0,0.0)),Some((0,None)));
    }

    #[test]
    fn all_four_shapes_have_distinct_visible_geometry() {
        let outlines: Vec<_> = ["Original","Circle","Capsule","HexagonHive"].iter().map(|shape| {
            let (config,layer) = fixture(shape,0); geometry(&config,&layer).slots[0].outline.clone()
        }).collect();
        for a in 0..outlines.len() { for b in a+1..outlines.len() { assert_ne!(outlines[a],outlines[b]); } }
    }

    #[test]
    fn one_through_four_children_are_drawn_and_hit_for_every_shape_and_style() {
        for shape in ["Original","Circle","Capsule","HexagonHive"] {
            for style in ["Wheel","Fan"] {
                for count in 1..=4 {
                    let (mut config,layer) = fixture(shape,count);
                    config.submenu_style = style.into(); config.auto_expand_sub_rings_on_popup = true;
                    let geometry = geometry(&config,&layer);
                    assert_eq!(geometry.slots.iter().filter(|slot| slot.child.is_some()).count(),8*count);
                    for slot in &geometry.slots {
                        assert!(contains(slot,slot.center),"{shape} {style} {count}");
                        assert_eq!(hit_for_parent(&config,&layer,slot.center,Some(slot.parent)),Some((slot.parent,slot.child)),"{shape} {style} {count}");
                    }
                }
            }
        }
    }

    #[test]
    fn gaps_and_outside_shapes_never_select_invisible_actions() {
        for shape in ["Original","Circle","Capsule","HexagonHive"] {
            let (config,layer) = fixture(shape,0);
            let angle = -FRAC_PI_2+PI/8.0;
            assert_eq!(hit(&config,&layer,Vec2::angled(angle)*92.5),None,"{shape}");
            assert_eq!(hit(&config,&layer,Vec2::new(0.0,-141.0)),None);
            let geometry = geometry(&config,&layer);
            let slot = &geometry.slots[0];
            let edge = slot.outline[0];
            assert!(contains(slot,edge));
        }
    }

    #[test]
    fn preview_and_runtime_share_invertible_geometry() {
        let (config,layer) = fixture("Capsule",4);
        let rect = Rect::from_min_size(Pos2::new(40.0,20.0),Vec2::new(400.0,330.0));
        for zoom in [0.5,1.0,2.0] {
            let scale = preview_scale(&config,rect,zoom);
            let local = geometry(&config,&layer).slots[0].center;
            let screen = rect.center()+local*scale;
            assert_eq!(hit(&config,&layer,(screen-rect.center())/scale),Some((0,None)));
        }
    }

    #[test]
    fn themes_and_independent_child_palette_preserve_argb() {
        let (mut config,_) = fixture("Original",0);
        for theme in ["paper","obsidian","forest","glacier","pixel"] {
            apply_theme(&mut config,theme); assert_eq!(config.selected_art_style_id,theme);
        }
        config.use_independent_sub_wheel_theme = true;
        config.sub_wheel_theme = "Custom".into();
        config.sub_wheel_custom_sector_bg = "#80443322".into();
        assert_eq!(palette(&config,true).background,Color32::from_rgba_unmultiplied(0x44,0x33,0x22,0x80));
        assert_ne!(palette(&config,false).background,palette(&config,true).background);
    }

    #[test]
    fn custom_svg_renders_and_invalid_svg_is_not_silently_replaced() {
        let image = raster_svg("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><circle cx=\"12\" cy=\"12\" r=\"8\"/></svg>",Color32::WHITE,32).unwrap();
        assert!(image.pixels.iter().any(|pixel| pixel.a() > 0));
        assert!(raster_svg("not a path",Color32::WHITE,32).is_err());
        let image = raster_svg("M100,100L200,100L200,200L100,200Z",Color32::WHITE,32).unwrap();
        assert!(image.pixels.iter().any(|pixel| pixel.a() > 0));
    }

    #[test]
    fn wheel_palette_corrects_low_contrast_custom_foregrounds() {
        let mut config = Config::default();
        config.app_theme = "Dark".into();
        config.custom_sector_bg = "#FF171717".into();
        config.custom_text = "#FF181818".into();
        config.use_independent_sub_wheel_theme = true;
        config.sub_wheel_theme = "Custom".into();
        config.sub_wheel_custom_sector_bg = "#FF171717".into();
        config.sub_wheel_custom_text = "#FF181818".into();
        for child in [false, true] {
            let colors = palette(&config,child);
            assert_eq!(colors.text,crate::ui::readable_text(Color32::from_rgb(24,24,24),colors.background,Color32::from_rgb(27,38,45)));
        }
    }

    #[test]
    fn icon_texture_creation_does_not_hold_context_storage_write_lock() {
        let context = egui::Context::default();
        let config = Config::default();
        let action = Action { icon_key:"Copy".into(), ..Action::default() };
        let first = icon_texture(&context,&action,&config,Color32::WHITE,24.0).unwrap().unwrap();
        let second = icon_texture(&context,&action,&config,Color32::WHITE,24.0).unwrap().unwrap();
        assert_eq!(first.id(),second.id());
    }

    #[test]
    fn icon_working_set_over_capacity_does_not_clear_and_reload_each_frame() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("icons");
        std::fs::create_dir(&source).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1,1,image::Rgba([25,70,130,255])))
            .write_to(&mut png,image::ImageFormat::Png).unwrap();
        let actions: Vec<_> = (0..257).map(|index| {
            let path = source.join(format!("{index}.png"));
            std::fs::write(&path,png.get_ref()).unwrap();
            Action { icon_key:format!("custom:{}",path.display()), ..Action::default() }
        }).collect();
        let context = egui::Context::default();
        let config = Config::default();
        let mut previous = Vec::new();
        for frame in 0..2 {
            let mut received = Vec::new();
            let mut output = context.run_ui(egui::RawInput::default(),|_| {
                for (index,action) in actions.iter().enumerate() {
                    let texture = icon_texture(&context,action,&config,Color32::WHITE,8.0);
                    if index < 256 { received.push(texture); }
                }
            });
            let uploaded = output.textures_delta.set.len();
            output.textures_delta.clear();
            let current: Vec<_> = received.into_iter().map(|texture| texture.unwrap().unwrap().id()).collect();
            let cached = context.data_mut(|data| data.get_temp_mut_or_default::<Icons>(egui::Id::unique("starpie-wheel-icons")).textures.len());
            assert_eq!(cached,256);
            if frame == 0 {
                previous = current;
                std::fs::remove_dir_all(&source).unwrap();
            } else {
                assert_eq!(current,previous);
                assert_eq!(uploaded,0);
            }
        }
        let replacement = directory.path().join("replacement.png");
        std::fs::write(&replacement,png.get_ref()).unwrap();
        let action = Action { icon_key:format!("custom:{}",replacement.display()), ..Action::default() };
        let mut texture = None;
        let mut output = context.run_ui(egui::RawInput::default(),|_| {
            texture = Some(icon_texture(&context,&action,&config,Color32::WHITE,8.0));
        });
        let uploaded = output.textures_delta.set.len();
        output.textures_delta.clear();
        assert!(texture.unwrap().unwrap().is_some());
        assert_eq!(uploaded,1);
        let cached = context.data_mut(|data| data.get_temp_mut_or_default::<Icons>(egui::Id::unique("starpie-wheel-icons")).textures.len());
        assert_eq!(cached,256);
    }

    #[test]
    fn all_geometry_is_fully_triangulated_including_square_corners() {
        for shape in ["Original","Circle","Capsule","HexagonHive"] {
            for corner in [0.0,13.0] {
                for sectors in [1,2,4,8,12] {
                    let (mut config,mut layer) = fixture(shape,4);
                    config.sector_corner_radius = corner;
                    config.sub_wheel_corner_radius = corner;
                    layer.sector_count = sectors;
                    layer.actions.resize(sectors,Action { sub_actions: vec![Action::default();4], ..Action::default() });
                    for slot in &geometry(&config,&layer).slots {
                        assert_eq!(slot.triangles.len(),slot.outline.len()-2,"{shape} {corner} {sectors}");
                    }
                }
            }
        }
    }

    #[test]
    fn visible_auto_expanded_fan_hits_match_the_topmost_painted_child() {
        let (mut config,layer) = fixture("Original",4);
        config.submenu_style = "Fan".into();
        config.auto_expand_sub_rings_on_popup = true;
        let geometry = geometry(&config,&layer);
        for slot in geometry.slots.iter().filter(|slot| slot.child.is_some()) {
            let topmost = geometry.slots.iter().rev().find(|other| other.child.is_some() && contains(other,slot.center)).unwrap();
            assert_eq!(hit(&config,&layer,slot.center),Some((topmost.parent,topmost.child)));
        }
    }
}
