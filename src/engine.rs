use egui::Vec2;

const DIRECTIONS: [&str; 8] = ["U", "UR", "R", "DR", "D", "DL", "L", "UL"];

#[derive(Default, Debug)]
pub struct Trail {
    pub points: Vec<Vec2>,
    directions: [usize; 3],
    segments: usize,
    pending_diagonal: Option<(usize, f32)>,
    anchor: Vec2,
    started: bool,
    cancelled: bool,
}

/// The runtime and existing callers share the same trajectory state.
pub type Trajectory = Trail;

impl Trail {
    pub fn push(&mut self, point: Vec2, threshold: f32) {
        if !point.is_finite() {
            return;
        }
        if !self.started {
            self.anchor = point;
            self.started = true;
            self.points.push(point);
            return;
        }
        if self.points.last().is_some_and(|last| (*last - point).length() < 2.0) {
            return;
        }
        if self.points.len() < 4096 {
            self.points.push(point);
        } else if let Some(last) = self.points.last_mut() {
            *last = point;
        }
        if self.cancelled {
            return;
        }
        let delta = point - self.anchor;
        let distance = delta.length();
        let threshold = if threshold.is_finite() { threshold.max(2.0) } else { 16.0 };
        if distance < threshold {
            return;
        }
        let angle = (delta.y.atan2(delta.x) + std::f32::consts::FRAC_PI_2)
            .rem_euclid(std::f32::consts::TAU);
        let step = std::f32::consts::FRAC_PI_4;
        let mut direction = ((angle + step * 0.5) / step) as usize % 8;
        if let Some(previous) = self.pending_diagonal.map(|(direction, _)| direction)
            .or_else(|| self.directions[..self.segments].last().copied()) {
            let difference = (angle - previous as f32 * step + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            // Hysteresis prevents a straight stroke near a direction boundary from becoming turns.
            if difference.abs() <= step * 0.5 + std::f32::consts::PI / 36.0 {
                direction = previous;
            }
        }
        self.anchor = point;
        if let Some((diagonal, length)) = self.pending_diagonal.take() {
            if direction == diagonal {
                let length = length + distance;
                if length < threshold * 2.0 {
                    self.pending_diagonal = Some((diagonal, length));
                } else {
                    self.commit_direction(diagonal);
                }
                return;
            }
            // A short diagonal bracketed by neighboring cardinals is a rounded corner.
            if direction % 2 != 0 || !adjacent(diagonal, direction) {
                self.commit_direction(diagonal);
            }
        }
        if self.cancelled { return; }
        let previous = self.directions[..self.segments].last().copied();
        if previous == Some(direction) { return; }
        if direction % 2 == 1 && previous.is_some_and(|previous| previous % 2 == 0 && adjacent(previous, direction))
            && distance < threshold * 2.0 {
            self.pending_diagonal = Some((direction, distance));
        } else {
            self.commit_direction(direction);
        }
    }

    fn commit_direction(&mut self, direction: usize) {
        if self.segments == self.directions.len() {
            self.cancelled = true;
        } else {
            self.directions[self.segments] = direction;
            self.segments += 1;
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled || (self.segments == self.directions.len() && self.pending_diagonal.is_some())
    }

    pub fn pattern(&self) -> String {
        if self.is_cancelled() {
            return String::new();
        }
        let mut pattern = String::with_capacity((self.segments + usize::from(self.pending_diagonal.is_some())) * 3);
        for direction in self.directions[..self.segments].iter().copied()
            .chain(self.pending_diagonal.map(|(direction, _)| direction)) {
            if !pattern.is_empty() { pattern.push('-'); }
            pattern.push_str(DIRECTIONS[direction]);
        }
        pattern
    }
}

fn adjacent(a: usize, b: usize) -> bool {
    (a + 1) % DIRECTIONS.len() == b || (b + 1) % DIRECTIONS.len() == a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(points: &[Vec2]) -> Trail {
        let mut trail = Trail::default();
        for &point in points {
            trail.push(point, 16.0);
        }
        trail
    }

    // Synthetic pointer replays model a rounded, noisy corner, not a hardware recording.
    const ROUNDED_DOWN_RIGHT: &[(f32, f32)] = &[
        (0., 0.), (1., 9.), (-1., 18.), (1., 28.), (0., 39.), (1., 50.),
        (0., 61.), (2., 73.), (7., 83.), (16., 92.), (27., 96.), (39., 97.),
        (51., 96.), (64., 98.), (77., 97.), (90., 98.),
    ];

    fn replay(points: &[(f32, f32)]) -> Trail {
        stroke(&points.iter().map(|&(x, y)| Vec2::new(x, y)).collect::<Vec<_>>())
    }

    #[test]
    fn rounded_noisy_down_right_corner_has_no_diagonal_transition() {
        let trail = replay(ROUNDED_DOWN_RIGHT);
        assert_eq!(trail.pattern(), "D-R");
        assert!(!trail.is_cancelled());
    }

    #[test]
    fn rounded_corners_work_in_every_orientation() {
        for (turns, expected) in [(0, "D-R"), (1, "L-D"), (2, "U-L"), (3, "R-U")] {
            let points: Vec<_> = ROUNDED_DOWN_RIGHT.iter().map(|&(mut x, mut y)| {
                for _ in 0..turns { (x, y) = (-y, x); }
                Vec2::new(x, y)
            }).collect();
            assert_eq!(stroke(&points).pattern(), expected);
        }
    }

    #[test]
    fn sustained_diagonal_between_cardinals_is_preserved() {
        let trail = replay(&[
            (0., 0.), (0., 20.), (1., 40.), (0., 60.),
            (16., 76.), (32., 92.), (48., 108.),
            (70., 109.), (92., 108.), (114., 109.),
        ]);
        assert_eq!(trail.pattern(), "D-DR-R");
    }

    #[test]
    fn final_short_diagonal_is_preserved_and_a_fourth_final_diagonal_cancels() {
        assert_eq!(replay(&[(0., 0.), (0., 30.), (16., 46.)]).pattern(), "D-DR");
        let trail = replay(&[(0., 0.), (0., -30.), (30., -30.), (30., 0.), (46., 16.)]);
        assert!(trail.is_cancelled());
        assert_eq!(trail.pattern(), "");
    }

    #[test]
    fn three_segments_with_two_rounded_corners_are_not_cancelled() {
        let mut points = ROUNDED_DOWN_RIGHT.to_vec();
        points.extend([(101., 92.), (110., 82.), (117., 72.), (120., 59.), (120., 46.)]);
        let mut trail = replay(&points);
        assert_eq!(trail.pattern(), "D-R-U");
        assert!(!trail.is_cancelled());
        trail.push(Vec2::new(99., 46.), 16.0);
        assert!(trail.is_cancelled());
        assert_eq!(trail.pattern(), "");
    }

    #[test]
    fn rounded_corner_replay_is_translation_scale_and_sampling_invariant() {
        for (scale, stride) in [(0.5, 1), (1.0, 2), (2.0, 1)] {
            let mut trail = Trail::default();
            for &(x, y) in ROUNDED_DOWN_RIGHT.iter().step_by(stride) {
                trail.push(Vec2::new(x * scale - 1500.0, y * scale - 700.0), 16.0 * scale);
            }
            assert_eq!(trail.pattern(), "D-R");
            assert!(!trail.is_cancelled());
        }
    }

    #[test]
    fn rounded_three_turn_prefix_does_not_hide_a_real_fourth_segment() {
        let mut points = ROUNDED_DOWN_RIGHT.to_vec();
        points.extend([(91., 78.), (90., 58.), (91., 38.), (70., 37.), (49., 38.)]);
        let trail = replay(&points);
        assert!(trail.is_cancelled());
        assert_eq!(trail.pattern(), "");
    }

    #[test]
    fn retained_visual_points_are_bounded_without_truncating_recognition() {
        let mut trail = Trail::default();
        for index in 0..10_000 { trail.push(Vec2::new(0.0,-(index as f32)*3.0),16.0); }
        assert_eq!(trail.points.len(),4096);
        assert_eq!(trail.points.last(),Some(&Vec2::new(0.0,-29_997.0)));
        assert_eq!(trail.pattern(),"U");
        assert!(!trail.is_cancelled());
    }
    #[test]
    fn filters_jitter_and_merges_direction() {
        let trail = stroke(&[Vec2::ZERO, Vec2::new(0.0, -3.0), Vec2::new(0.0, -30.0),
            Vec2::new(0.0, -60.0), Vec2::new(40.0, -60.0)]);
        assert_eq!(trail.pattern(), "U-R");
    }

    #[test]
    fn diagonal_is_not_two_segments() {
        assert_eq!(stroke(&[Vec2::ZERO, Vec2::new(40.0, 40.0)]).pattern(), "DR");
    }

    #[test]
    fn fourth_segment_cancels_instead_of_executing_prefix() {
        let mut trail = stroke(&[Vec2::ZERO, Vec2::new(0.0, -30.0), Vec2::new(30.0, -30.0),
            Vec2::new(30.0, 0.0)]);
        assert_eq!(trail.pattern(), "U-R-D");
        trail.push(Vec2::ZERO, 16.0);
        assert!(trail.is_cancelled());
        assert_eq!(trail.pattern(), "");
        trail.push(Vec2::new(0.0, -60.0), 16.0);
        assert!(trail.is_cancelled());
        assert_eq!(trail.pattern(), "");
    }

    #[test]
    fn tiny_fourth_turn_does_not_cancel() {
        let trail = stroke(&[Vec2::ZERO, Vec2::new(0.0, -30.0), Vec2::new(30.0, -30.0),
            Vec2::new(30.0, 0.0), Vec2::new(25.0, 0.0)]);
        assert!(!trail.is_cancelled());
        assert_eq!(trail.pattern(), "U-R-D");
    }

    #[test]
    fn direction_boundary_jitter_keeps_one_segment() {
        let first = Vec2::angled(-std::f32::consts::FRAC_PI_2 + 21.0_f32.to_radians()) * 30.0;
        let second = first + Vec2::angled(-std::f32::consts::FRAC_PI_2 + 24.0_f32.to_radians()) * 30.0;
        assert_eq!(stroke(&[Vec2::ZERO, first, second]).pattern(), "U");
    }

    #[test]
    fn threshold_boundary_and_nonfinite_input_are_safe() {
        let mut trail = Trail::default();
        trail.push(Vec2::ZERO, 16.0);
        trail.push(Vec2::new(f32::NAN, 0.0), 16.0);
        trail.push(Vec2::new(0.0, -15.9), 16.0);
        assert_eq!(trail.pattern(), "");
        trail.push(Vec2::new(0.0, -18.0), 16.0);
        assert_eq!(trail.pattern(), "U");
        assert!(trail.points.iter().all(|point| point.is_finite()));
    }
}
