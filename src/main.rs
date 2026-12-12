#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use anyhow::Result;
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|s| s == "--plugin-worker") {
        return starpie_rs::plugins::worker_main(&args);
    }
    if args.iter().any(|s| s == "--help") {
        println!("StarPie Rust\n  --config PATH   Use a configuration file\n  --hidden        Start in the tray\n  --check-config  Validate configuration without enabling hooks\n  --help          Show this help");
        return Ok(());
    }
    let path = args.windows(2).find(|w| w[0] == "--config").map(|w| std::path::PathBuf::from(&w[1])).unwrap_or_else(|| starpie_rs::config::config_dir().join("config.json"));
    let config = if path.exists() { starpie_rs::config::load(&path)? } else { starpie_rs::model::Config::default() };
    if args.iter().any(|s| s == "--check-config") {
        let mut config = config;
        config.normalize()?;
        println!("Configuration valid: {} profiles", config.profiles.len());
        return Ok(());
    }
    let hidden = args.iter().any(|s| s == "--hidden");
    #[cfg(target_os = "macos")]
    let _finder_url_handler = starpie_rs::finder_integration::install_url_handler()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("StarPie 设置控制台").with_inner_size([1280.0,820.0]).with_min_inner_size([900.0,620.0]).with_visible(!hidden),
        ..Default::default()
    };
    eframe::run_native("StarPie Rust", options, Box::new(move |cc| Ok(Box::new(starpie_rs::app::App::new(cc,config,path,hidden)))))
        .map_err(|error| anyhow::anyhow!("Native GUI failed: {error}"))
}
