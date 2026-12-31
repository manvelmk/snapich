#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(any(not(windows), feature = "test-camera"), allow(dead_code))]

#[cfg_attr(not(windows), allow(dead_code))]
mod cuts;
mod library_model;
#[cfg_attr(not(windows), allow(dead_code))]
mod doc;
#[cfg_attr(not(windows), allow(dead_code))]
mod paint;
#[cfg_attr(not(windows), allow(dead_code))]
mod project;
#[cfg_attr(not(windows), allow(dead_code))]
mod mixer;
mod pixels;
mod settings;
#[cfg_attr(not(windows), allow(dead_code))]
mod webcam_model;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod editor;
#[cfg(windows)]
mod images;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod mf;
#[cfg(windows)]
mod notice;
#[cfg(windows)]
mod output;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod player;
#[cfg(windows)]
mod record_bar;
#[cfg(windows)]
mod recorder;
#[cfg(windows)]
mod settings_window;
#[cfg(windows)]
mod startup;
#[cfg(windows)]
mod trim;
#[cfg(windows)]
mod video_editor;
#[cfg(windows)]
mod webcam;

#[cfg(windows)]
fn main() {
    app::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Snapich only runs on Windows.");
}
