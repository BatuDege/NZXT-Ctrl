use crate::hid::controllers;
use crate::profiles::Profiles;
use crate::windows_startup;
use std::io;
use std::thread;
use std::time::Duration;
use windows_sys::core::{PCWSTR, w};

pub const ARG: &str = "--apply-lighting";
const RUN_VALUE: PCWSTR = w!("NZXT Ctrl Lighting");
const ATTEMPTS: usize = 6;
const RETRY_DELAY: Duration = Duration::from_secs(2);

pub fn has_startup_entry() -> io::Result<bool> {
    windows_startup::has_entry(RUN_VALUE)
}

pub fn set_startup(enabled: bool) -> io::Result<()> {
    windows_startup::set_entry(RUN_VALUE, ARG, enabled).map_err(|error| {
        io::Error::other(format!(
            "Beleuchtungs-Autostart konnte nicht aktualisiert werden. {error}"
        ))
    })
}

pub fn run() -> io::Result<()> {
    let profiles = Profiles::load(&Profiles::path()?)?;
    let Some(mut pending) = profiles.active_lighting().cloned() else {
        return Ok(());
    };
    if pending.is_empty() {
        return Ok(());
    }

    // USB controllers can become available shortly after Windows starts this command.
    for attempt in 0..ATTEMPTS {
        if attempt != 0 {
            thread::sleep(RETRY_DELAY);
        }
        for device in controllers().unwrap_or_default() {
            let channels: Vec<_> = (1..=device.channels)
                .filter_map(|channel| {
                    let key = device.lighting_channel_key(channel);
                    pending.get(&key).map(|setting| (channel, setting.output()))
                })
                .collect();
            if !channels.is_empty() && device.set_colors(&channels).is_ok() {
                for (channel, _) in channels {
                    pending.remove(&device.lighting_channel_key(channel));
                }
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
    }
    Err(io::Error::other(
        "Einige gespeicherte RGB-Kanäle konnten nicht aktualisiert werden.",
    ))
}
