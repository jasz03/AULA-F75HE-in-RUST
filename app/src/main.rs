#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auto_profiles;
mod draft;
mod front_app;
mod gif_import;
mod gif_library;
mod key_state;
mod keyboard_view;
mod keys_screen;
mod lighting_screen;
mod music;
mod profiles_screen;
mod ripple;
mod screen_sync;
mod sound;
mod theme;
mod triggers_screen;
mod ui;
mod worker;

use device::{HidKeyboard, aula_hub_running};
use eframe::egui;

use profiles_screen::Folders;
use std::{
    fs::{self, File},
    path::Path,
    sync::mpsc,
    thread,
    time::Duration,
};
use worker::Config;

fn main() -> eframe::Result {
    // Backups stay in the project folder, wherever the .exe is started from.
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("app is in a workspace");
    let folders = Folders {
        backups: project.join("backups"),
        profiles: project.join("profiles"),
        gifs: project.join("gifs"),
    };
    // Two copies would mix up each other's answers from the keyboard.
    let lock = fs::create_dir_all(&folders.backups)
        .and_then(|()| File::create(folders.backups.join("app.lock")))
        .expect("the project folder is writable");
    if lock.try_lock().is_err() {
        rfd::MessageDialog::new()
            .set_title("AULA F75 HE")
            .set_description("The app is already open.")
            .show();
        return Ok(());
    }
    // Closed when the worker is done, so that the app never exits during a write.
    let (working, worker_done) = mpsc::channel::<()>();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([1080.0, 640.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "AULA F75 HE",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            let (request_tx, request_rx) = mpsc::channel();
            let (event_tx, event_rx) = mpsc::channel();
            let (app_tx, app_rx) = mpsc::channel();
            let ctx = cc.egui_ctx.clone();
            front_app::watch(app_tx, move || ctx.request_repaint());
            let ctx = cc.egui_ctx.clone();
            let config = Config {
                backup_dir: folders.backups.clone(),
                profile_dir: folders.profiles.clone(),
                hub_running: aula_hub_running,
                writable: ui::WRITABLE.to_vec(),
                live: true,
                pressed: key_state::pressed,
                screen: screen_sync::colors,
                listen: sound::listen,
            };
            thread::spawn(move || {
                let _working = working;
                worker::run(
                    HidKeyboard::open,
                    HidKeyboard::available,
                    &config,
                    &request_rx,
                    |event| {
                        let _ = event_tx.send(event);
                        ctx.request_repaint();
                    },
                );
            });
            Ok(Box::new(ui::App::new(
                request_tx, event_rx, app_rx, folders,
            )))
        }),
    );
    let _ = worker_done.recv_timeout(Duration::from_secs(20));
    result
}
