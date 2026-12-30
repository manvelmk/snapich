#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod pixels;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod bench;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod output;

#[cfg(windows)]
fn main() {
    app::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Snapich only runs on Windows.");
}
