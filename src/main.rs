#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod fans;
#[cfg(windows)]
mod hid;
#[cfg(any(windows, test))]
mod lighting;
#[cfg(windows)]
mod profiles;
#[cfg(windows)]
mod system_info;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    if let Err(error) = ui::run() {
        ui::show_startup_error(&error);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("NZXT Ctrl benötigt Windows.");
}
