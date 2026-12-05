use super::{Layout, Tab, Theme, Window, get_text, set_text};
use crate::fans::{FAN_CHANNELS, FanMode, FanSettings, FanStatus};
use crate::hid::Controller;
use crate::profiles::Profiles;
use std::cell::Cell;
use std::io;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::EM_SETCUEBANNER;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const FAN_READ_INTERVAL: Duration = Duration::from_secs(3);
const TEMPERATURE_MAX_AGE: Duration = Duration::from_secs(12);

pub(super) struct FanRow {
    pub channel: u8,
    pub key: String,
    pub name: HWND,
    pub mode: HWND,
    pub apply: HWND,
    pub settings: Cell<Option<FanSettings>>,
    duty: HWND,
    points: [(HWND, HWND); 4],
    status: HWND,
    target: HWND,
}

impl FanRow {
    pub fn create(
        layout: &mut Layout,
        theme: &Theme,
        device: &Controller,
        channel: u8,
        y: i32,
        profiles: &Profiles,
    ) -> io::Result<Self> {
        let key = crate::fan_agent::channel_key(&device.id, channel);
        let settings = profiles
            .fans
            .get(&key)
            .copied()
            .filter(|value| value.valid());
        let initial = settings.unwrap_or_default();
        layout.label(
            &format!("Lüfter {channel:02}"),
            [48, y + 7, 100, 24],
            theme.normal,
        )?;
        let name = layout.edit(
            profiles.names.get(&key).map(String::as_str).unwrap_or(""),
            [154, y + 5, 230, 24],
            theme.normal,
            false,
        )?;
        unsafe { SendMessageW(name, EM_SETCUEBANNER, 0, w!("Lüfter benennen") as isize) };
        let status = layout.label("—", [405, y + 7, 182, 24], theme.normal)?;
        let mode = layout.choices(
            &["Manuell", "CPU-Kurve", "GPU-Kurve"],
            [596, y + 5, 151, 120],
            theme.normal,
        )?;
        unsafe { SendMessageW(mode, CB_SETCURSEL, initial.mode as usize, 0) };
        let apply = layout.button("Setzen", [767, y, 109, 34], theme.normal, false)?;
        layout.label("Manuell", [154, y + 45, 70, 20], theme.small)?;
        let duty = layout.edit(
            &initial.manual_duty.to_string(),
            [227, y + 41, 52, 24],
            theme.normal,
            true,
        )?;
        layout.label("%", [285, y + 45, 20, 20], theme.small)?;
        layout.label("Kurve", [340, y + 45, 51, 20], theme.small)?;
        let mut points = [(std::ptr::null_mut(), std::ptr::null_mut()); 4];
        for (index, (&(temperature, percent), controls)) in
            initial.points.iter().zip(&mut points).enumerate()
        {
            let x = 393 + index as i32 * 121;
            *controls = (
                layout.edit(
                    &temperature.to_string(),
                    [x, y + 41, 42, 24],
                    theme.normal,
                    true,
                )?,
                layout.edit(
                    &percent.to_string(),
                    [x + 66, y + 41, 42, 24],
                    theme.normal,
                    true,
                )?,
            );
            layout.label("°C", [x + 44, y + 45, 22, 20], theme.small)?;
            layout.label("%", [x + 109, y + 45, 16, 20], theme.small)?;
        }
        let target = layout.label("", [154, y + 71, 722, 22], theme.small)?;
        let row = Self {
            channel,
            key,
            name,
            mode,
            apply,
            settings: Cell::new(settings),
            duty,
            points,
            status,
            target,
        };
        row.update_mode();
        Ok(row)
    }

    fn selected_mode(&self) -> FanMode {
        match unsafe { SendMessageW(self.mode, CB_GETCURSEL, 0, 0) } {
            1 => FanMode::Cpu,
            2 => FanMode::Gpu,
            _ => FanMode::Manual,
        }
    }

    pub fn update_mode(&self) {
        let manual = self.selected_mode() == FanMode::Manual;
        unsafe {
            EnableWindow(self.duty, manual.into());
            for (temperature, percent) in self.points {
                EnableWindow(temperature, (!manual).into());
                EnableWindow(percent, (!manual).into());
            }
        }
    }

    pub fn edited_settings(&self) -> io::Result<FanSettings> {
        let mut settings = self.settings.get().unwrap_or_default();
        let number = |control| get_text(control).trim().parse::<u8>().unwrap_or(u8::MAX);
        settings.mode = self.selected_mode();
        if settings.mode == FanMode::Manual {
            settings.manual_duty = number(self.duty);
        } else {
            settings.points = self.points.map(|(temp, duty)| (number(temp), number(duty)));
        }
        if !settings.valid() {
            let hint = if settings.mode == FanMode::Manual {
                "Sollwert muss zwischen 0 und 100 % liegen."
            } else {
                "Kurve: steigende Temperaturen (0–110 °C) und gleichbleibende oder steigende Werte (0–100 %)."
            };
            return Err(io::Error::other(format!(
                "Lüfter {:02} – {hint}",
                self.channel
            )));
        }
        Ok(settings)
    }

    pub fn set_settings(&self, settings: FanSettings) {
        self.settings.set(Some(settings));
    }

    fn show_target(&self, mode: FanMode, temperature: Option<f64>, duty: u8) {
        let sensor = match mode {
            FanMode::Manual => None,
            FanMode::Cpu => Some("CPU"),
            FanMode::Gpu => Some("GPU"),
        };
        let text = match (sensor, temperature) {
            (None, _) => format!("Manuell · Sollwert {duty} %"),
            (Some(sensor), Some(temp)) => format!("{sensor} {temp:.1} °C · Sollwert {duty} %"),
            (Some("CPU"), None) => {
                format!("CPU-Temperatur fehlt · {duty} % · Sensor-Dienst prüfen")
            }
            (Some(sensor), None) => format!("{sensor}-Temperatur fehlt · Sollwert {duty} %"),
        };
        if get_text(self.target) != text {
            set_text(self.target, &text);
        }
    }
}

struct FanResult {
    id: String,
    status: io::Result<[FanStatus; FAN_CHANNELS as usize]>,
}

pub(super) struct FanPoll {
    receiver: Receiver<Vec<FanResult>>,
    stale: bool,
}

impl Window {
    pub(super) fn has_curves(&self) -> bool {
        self.groups
            .borrow()
            .iter()
            .flat_map(|group| &group.fans)
            .any(|fan| {
                fan.settings
                    .get()
                    .is_some_and(|settings| settings.mode != FanMode::Manual)
            })
    }

    pub(super) fn discard_fan_poll(&self) {
        if let Some(poll) = self.fan_poll.borrow_mut().as_mut() {
            poll.stale = true;
        }
        self.next_fan_poll.set(Instant::now());
    }

    pub(super) fn poll_fans(&self) {
        let mut pending = self.fan_poll.borrow_mut();
        if let Some(poll) = pending.as_ref() {
            match poll.receiver.try_recv() {
                Ok(results) if !poll.stale => self.show_fan_results(results),
                Ok(_) | Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => return,
            }
            *pending = None;
        }
        let now = Instant::now();
        if now < self.next_fan_poll.get() {
            return;
        }
        if self.tab.get() != Tab::Fans {
            return;
        }
        let details = self.details.borrow();
        let hardware = details
            .hardware_sampled
            .filter(|time| now.duration_since(*time) <= TEMPERATURE_MAX_AGE)
            .map(|_| &details.hardware);
        let jobs: Vec<_> = self
            .groups
            .borrow()
            .iter()
            .filter(|group| !group.fans.is_empty())
            .map(|group| {
                for fan in &group.fans {
                    if let Some(settings) = fan.settings.get() {
                        let temperature = settings.temperature(
                            hardware.and_then(|sample| sample.cpu_temperature),
                            hardware.and_then(|sample| sample.gpu_temperature),
                        );
                        let duty = settings.duty(temperature);
                        fan.show_target(settings.mode, temperature, duty);
                    }
                }
                group.device.clone()
            })
            .collect();
        self.next_fan_poll.set(now + FAN_READ_INTERVAL);
        if jobs.is_empty() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let worker = thread::Builder::new().spawn(move || {
            let results = jobs
                .iter()
                .map(|device| FanResult {
                    id: device.id.clone(),
                    status: device.fan_status(),
                })
                .collect();
            let _ = sender.send(results);
        });
        if worker.is_ok() {
            *pending = Some(FanPoll {
                receiver,
                stale: false,
            });
        } else {
            self.status("Lüftersteuerung konnte nicht gestartet werden.");
        }
    }

    fn show_fan_results(&self, results: Vec<FanResult>) {
        let groups = self.groups.borrow();
        for result in results {
            let Some(group) = groups.iter().find(|group| group.device.id == result.id) else {
                continue;
            };
            for (index, fan) in group.fans.iter().enumerate() {
                let text = match &result.status {
                    Ok(status) => format!("{} U/min · {} %", status[index].rpm, status[index].duty),
                    Err(error) if error.raw_os_error() == Some(32) => "USB belegt".into(),
                    Err(_) => "Nicht verfügbar".into(),
                };
                set_text(fan.status, &text);
            }
        }
    }
}
