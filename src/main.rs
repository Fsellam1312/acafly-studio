#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]

mod app;
mod audio;
mod library;
mod simple;
mod ui;

// moteur : bibliothèque partagée avec le plugin (src/lib.rs)
use acafly_studio::{dsp, export, midi_export, params, seq, util, wav};

fn main() -> eframe::Result<()> {
    util::ensure_dirs();
    // sans console : toute panique est tracée dans Musique\acaFly Studio\logs\acafly.log
    std::panic::set_hook(Box::new(|info| util::log(&format!("PANIC : {info}"))));
    let mut viewport = egui::ViewportBuilder::default().with_title("acaFly Studio");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([1024.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native("acaFly Studio", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
