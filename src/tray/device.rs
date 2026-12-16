use super::battery::{self, BatteryStatus};
use crate::hid::{hid_interfaces, open_path};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};

pub struct MonitorState {
    pub reading: Option<Reading>,
    pub error: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Reading {
    pub battery: BatteryStatus,
    pub connection: String,
    pub measured_at: u64,
}

const VENDOR_ID: u16 = 0x1E71;
const DONGLE_ID: u16 = 0x2101;
const WIRED_ID: u16 = 0x2129;
const USAGE_PAGE: u16 = 0xFFCA;
const INITIAL_RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);

struct Connection {
    device: OwnedHandle,
    path: Vec<u16>,
    caps: HIDP_CAPS,
    name: &'static str,
}

fn read_connected(
    active: &mut Option<Connection>,
    errors: &mut Vec<String>,
) -> Option<(BatteryStatus, &'static str)> {
    let mut failed_path = None;
    if let Some(connection) = active.take() {
        match battery::read_battery(&connection.device, &connection.caps) {
            Ok(status) => {
                let name = connection.name;
                *active = Some(connection);
                return Some((status, name));
            }
            Err(error) => {
                errors.push(format!("{}: {error}", connection.name));
                failed_path = Some(connection.path);
            }
        }
    }

    let interfaces = hid_interfaces()
        .inspect_err(|error| errors.push(format!("HID-Fehler: {error}")))
        .ok()?;
    let mut candidates = Vec::new();
    for path in interfaces
        .split_inclusive(|&unit| unit == 0)
        .take_while(|path| path.len() > 1)
    {
        if failed_path.as_deref() == Some(path) {
            continue;
        }
        let Ok(handle) = open_path(path, 0) else {
            continue;
        };
        let raw = handle.as_raw_handle();
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        if !unsafe { HidD_GetAttributes(raw, &mut attributes) } || attributes.VendorID != VENDOR_ID
        {
            continue;
        }
        let (priority, name) = match attributes.ProductID {
            WIRED_ID => (0, "USB-Kabel"),
            DONGLE_ID => (1, "2,4-GHz-Dongle"),
            _ => continue,
        };
        let mut data = Default::default();
        if !unsafe { HidD_GetPreparsedData(raw, &mut data) } {
            continue;
        }
        let mut caps = HIDP_CAPS::default();
        let status = unsafe { HidP_GetCaps(data, &mut caps) };
        unsafe { HidD_FreePreparsedData(data) };
        if status == HIDP_STATUS_SUCCESS
            && (caps.UsagePage, caps.Usage) == (USAGE_PAGE, 1)
            && matches!(caps.InputReportByteLength, 64 | 65)
            && matches!(caps.OutputReportByteLength, 64 | 65)
        {
            candidates.push((priority, name, path, caps));
        }
    }
    candidates.sort_by_key(|&(priority, ..)| priority);
    for (_, name, path, caps) in candidates {
        let result = open_path(path, GENERIC_READ | GENERIC_WRITE).and_then(|device| {
            let status = battery::read_battery(&device, &caps)?;
            *active = Some(Connection {
                device,
                path: path.to_vec(),
                caps,
                name,
            });
            Ok(status)
        });
        match result {
            Ok(status) => return Some((status, name)),
            Err(error) => errors.push(format!("{name}: {error}")),
        }
    }
    None
}
pub enum MonitorCommand {
    Refresh,
    SetInterval(Duration),
}

pub fn start_monitor(
    tx: Sender<MonitorState>,
    commands: Receiver<MonitorCommand>,
    mut interval: Duration,
    wake_ui: impl Fn() + Send + 'static,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut active = None;
        let mut retry_delay = INITIAL_RETRY_DELAY;
        loop {
            let mut errors = Vec::new();
            let reading =
                read_connected(&mut active, &mut errors).map(|(battery, connection)| Reading {
                    battery,
                    connection: connection.to_owned(),
                    measured_at: super::history::timestamp(),
                });
            let delay = poll_delay(reading.is_some(), interval, &mut retry_delay);
            let state = MonitorState {
                reading,
                error: (!errors.is_empty()).then(|| errors.join("\n")),
            };
            if tx.send(state).is_err() {
                return;
            }
            wake_ui();

            match commands.recv_timeout(delay) {
                Ok(command) => {
                    for command in std::iter::once(command).chain(commands.try_iter()) {
                        match command {
                            MonitorCommand::Refresh => {
                                active = None;
                                retry_delay = INITIAL_RETRY_DELAY;
                            }
                            MonitorCommand::SetInterval(new_interval) => interval = new_interval,
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    })
}

fn poll_delay(connected: bool, interval: Duration, retry_delay: &mut Duration) -> Duration {
    if connected {
        *retry_delay = INITIAL_RETRY_DELAY;
        return interval;
    }

    let delay = *retry_delay;
    *retry_delay = (delay * 2).min(MAX_RETRY_DELAY);
    delay
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "benötigt eine eingeschaltete NZXT Lift Elite Wireless"]
    fn reads_live_lift_elite_battery() {
        let (battery, _) = read_connected(&mut None, &mut Vec::new())
            .expect("Keine Akkuantwort der Lift Elite Wireless");
        eprintln!("{} %, lädt: {}", battery.percentage, battery.charging);
    }

    #[test]
    fn disconnected_search_backs_off_until_a_successful_poll() {
        let interval = Duration::from_secs(30);
        let mut retry_delay = INITIAL_RETRY_DELAY;

        for seconds in [5, 10, 20, 40, 60, 60] {
            assert_eq!(
                poll_delay(false, interval, &mut retry_delay),
                Duration::from_secs(seconds)
            );
        }
        assert_eq!(poll_delay(true, interval, &mut retry_delay), interval);
        assert_eq!(
            poll_delay(false, interval, &mut retry_delay),
            INITIAL_RETRY_DELAY
        );
    }
}
