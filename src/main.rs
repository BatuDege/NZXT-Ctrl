#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod battery_agent;
#[cfg(windows)]
mod fan_agent;
#[cfg(any(windows, test))]
mod fans;
#[cfg(windows)]
mod hid;
#[cfg(any(windows, test))]
mod lighting;
#[cfg(windows)]
mod lighting_startup;
#[cfg(windows)]
mod profiles;
#[cfg(windows)]
mod sensor_service;
#[cfg(windows)]
mod system_info;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod windows_startup;

#[cfg(windows)]
fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == fan_agent::AGENT_ARG)
    {
        if fan_agent::run().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--sensor-service")
    {
        std::process::exit(sensor_service::dispatch());
    }
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
    {
        Some(battery_agent::ARG) => {
            if battery_agent::run().is_err() {
                std::process::exit(1);
            }
            return;
        }
        Some(lighting_startup::ARG) => {
            if lighting_startup::run().is_err() {
                std::process::exit(1);
            }
            return;
        }
        Some("--demo-history") => {
            if let Err(error) = tray::run_history_demo() {
                ui::show_startup_error(&std::io::Error::other(error.to_string()));
            }
            return;
        }
        Some("--open-mouse") => {
            if let Err(error) = ui::run(true) {
                ui::show_startup_error(&error);
            }
            return;
        }
        Some("--uninstall") => {
            if let Err(error) = ui::start_uninstall() {
                ui::show_startup_error(&error);
                std::process::exit(1);
            }
            return;
        }
        Some("--setup-install-sensors") => {
            std::process::exit(sensor_setup_exit_code(ui::install_cpu_sensors()));
        }
        Some("--setup-uninstall-sensor-service") => {
            std::process::exit(sensor_setup_exit_code(ui::uninstall_sensor_service()));
        }
        _ => {}
    }
    if let Err(error) = ui::run(false) {
        ui::show_startup_error(&error);
    }
}

#[cfg(windows)]
fn sensor_setup_exit_code(child: std::io::Result<std::process::Child>) -> i32 {
    child
        .and_then(|mut child| child.wait())
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(1)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("NZXT Ctrl benötigt Windows.");
}
