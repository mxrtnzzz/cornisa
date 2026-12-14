#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cornisa_shell::{autostart, taskbar};
use std::time::Duration;

mod app;
mod backdrop;
mod board;
mod calendar;
mod guardian;
mod lens;
mod motion;
mod pane;
mod popup;
mod prefs;
mod render;
mod start_menu;
mod switcher;

fn main() {
    std::panic::set_hook(Box::new(|p| cornisa_config::note!("cornisa: {p}")));
    cornisa_config::note!("Cornisa {} abierta", env!("CARGO_PKG_VERSION"));
    if std::env::args().any(|a| a == autostart::AT_SIGN_IN) {
        wait_for_windows();
    }
    if let Err(e) = app::run() {
        cornisa_config::note!("cornisa: {e}");
        std::process::exit(1);
    }
}

/// At sign-in this may run before the Explorer has made its taskbar, and there is nothing to take the
/// place of until then. A few looks, once; after half a minute, go on without it.
fn wait_for_windows() {
    for _ in 0..300 {
        if taskbar::find().is_some() {
            // It exists a little before it can answer.
            return std::thread::sleep(Duration::from_millis(500));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
