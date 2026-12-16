mod battery;
mod device;
pub mod history;
mod icon;
pub mod settings;
pub mod system;
mod ui;

use device::{MonitorCommand, MonitorState, Reading};
use history::History;
use settings::Settings;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub use ui::{run_history_demo, runtime_label};

pub const BATTERY_UPDATE: u32 = WM_APP + 2;
const STARTUP_TOOLTIP: &str = "NZXT Lift Elite · Gerätesuche";

pub struct Battery {
    pub percent: u16,
    pub voltage_mv: u16,
    pub charging: bool,
    pub connection: String,
    pub remaining_runtime: Option<Duration>,
}

enum TrayEvent {
    Click(TrayIconEvent),
    Menu(MenuEvent),
}

pub struct TrayEvents(Receiver<TrayEvent>);

impl TrayEvents {
    pub fn start(window: HWND) -> Self {
        let (tray_tx, tray_events) = mpsc::channel();
        let click_tx = tray_tx.clone();
        let window = window as usize;
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) && click_tx.send(TrayEvent::Click(event)).is_ok()
            {
                wake_window(window);
            }
        }));
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event| {
            if tray_tx.send(TrayEvent::Menu(event)).is_ok() {
                wake_window(window);
            }
        })));
        Self(tray_events)
    }
}

fn wake_window(window: usize) {
    unsafe { PostMessageW(window as HWND, BATTERY_UPDATE, 0, 0) };
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct BatteryView {
    reading: Option<Reading>,
    pub connected: bool,
    pub polled: bool,
    pub last_error: Option<(String, u64)>,
    pub history: History,
    remaining_runtime: Option<Duration>,
    pub history_error: Option<String>,
    pub settings_status: String,
    pub settings_revision: u64,
    pub settings: Settings,
    pub tray_visible: bool,
}

impl BatteryView {
    pub fn battery(&self) -> Option<Battery> {
        self.reading.as_ref().map(|reading| Battery {
            percent: reading.battery.percentage,
            voltage_mv: reading.battery.voltage_mv,
            charging: reading.battery.charging,
            connection: reading.connection.clone(),
            remaining_runtime: self.remaining_runtime,
        })
    }

    pub fn measured_at(&self) -> Option<u64> {
        self.reading.as_ref().map(|reading| reading.measured_at)
    }
}

pub struct BatteryMonitor {
    receiver: Receiver<MonitorState>,
    worker: Option<(Sender<MonitorCommand>, JoinHandle<()>)>,
    pub view: BatteryView,
    tray: Option<TrayIcon>,
    warning_tray: Option<(TrayIcon, Instant)>,
    menu: Menu,
    tray_icon_state: icon::IconState,
    tray_tooltip: String,
    battery_item: MenuItem,
    refresh_item: MenuItem,
    open_item: MenuItem,
    hide_item: MenuItem,
    low_battery_warned: bool,
}

impl BatteryMonitor {
    pub fn start(window: HWND) -> io::Result<Self> {
        let (history, history_error) = match History::load() {
            Ok(history) => (history, None),
            Err(error) => (
                History::default(),
                Some(format!("Akkuverlauf konnte nicht geladen werden: {error}")),
            ),
        };
        let (settings, settings_error) = match Settings::load() {
            Ok(settings) => (settings, None),
            Err(error) => (
                Settings::default(),
                Some(format!(
                    "Einstellungen konnten nicht geladen werden: {error}"
                )),
            ),
        };
        let menu = Menu::new();
        let battery_item = MenuItem::new("Akku: Wird abgefragt …", false, None);
        let refresh_item = MenuItem::new("Jetzt aktualisieren", true, None);
        let open_item = MenuItem::new("Maus in NZXT Ctrl öffnen", true, None);
        let hide_item = MenuItem::new("Akkusymbol ausblenden", true, None);
        menu.append_items(&[
            &battery_item,
            &PredefinedMenuItem::separator(),
            &refresh_item,
            &open_item,
            &PredefinedMenuItem::separator(),
            &hide_item,
        ])
        .map_err(io::Error::other)?;

        let (tx, receiver) = mpsc::channel();
        let (commands, command_rx) = mpsc::channel();
        let window = window as usize;
        let worker = device::start_monitor(tx, command_rx, settings.interval(), move || {
            wake_window(window)
        });
        Ok(Self {
            receiver,
            worker: Some((commands, worker)),
            view: BatteryView {
                history,
                history_error,
                settings,
                settings_status: settings_error.unwrap_or_default(),
                ..BatteryView::default()
            },
            tray: None,
            warning_tray: None,
            menu,
            tray_icon_state: icon::IconState::default(),
            tray_tooltip: STARTUP_TOOLTIP.to_owned(),
            battery_item,
            refresh_item,
            open_item,
            hide_item,
            low_battery_warned: false,
        })
    }

    pub fn refresh(&self) -> io::Result<()> {
        self.send(MonitorCommand::Refresh)
    }

    fn send(&self, command: MonitorCommand) -> io::Result<()> {
        self.worker
            .as_ref()
            .expect("battery worker")
            .0
            .send(command)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Mausabfrage nicht verfügbar"))
    }

    pub fn apply_settings(&mut self, settings: Settings) -> io::Result<()> {
        settings
            .save()
            .map_err(|error| io::Error::other(format!("Speichern fehlgeschlagen: {error}")))?;
        if self.view.settings.warning_percent != settings.warning_percent {
            self.low_battery_warned = false;
        }
        let interval_changed = self.view.settings.interval_seconds != settings.interval_seconds;
        self.view.settings = settings;
        self.warn_if_low();
        if interval_changed {
            self.send(MonitorCommand::SetInterval(settings.interval()))?;
        }
        Ok(())
    }

    pub fn toggle_tray(&mut self) -> io::Result<()> {
        if self.tray.is_some() {
            self.tray.take();
            self.view.tray_visible = false;
            return Ok(());
        }
        self.show_tray()
    }

    pub fn expire_warning_icon(&mut self) {
        if self
            .warning_tray
            .as_ref()
            .is_some_and(|(_, shown)| shown.elapsed() >= Duration::from_secs(30))
        {
            self.warning_tray = None;
        }
    }

    pub fn update(&mut self, tray_events: &TrayEvents) -> io::Result<bool> {
        loop {
            match self.receiver.try_recv() {
                Ok(state) => self.set_state(state),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "Mausabfrage nicht verfügbar",
                    ));
                }
            }
        }
        let mut open_mouse = false;
        while let Ok(event) = tray_events.0.try_recv() {
            let Some(tray) = &self.tray else { continue };
            match event {
                TrayEvent::Click(event) if event.id() == tray.id() => open_mouse = true,
                TrayEvent::Menu(event) if event.id == self.open_item.id() => open_mouse = true,
                TrayEvent::Menu(event) if event.id == self.refresh_item.id() => self.refresh()?,
                TrayEvent::Menu(event) if event.id == self.hide_item.id() => {
                    self.toggle_tray()?;
                }
                _ => {}
            }
        }
        Ok(open_mouse)
    }

    fn set_state(&mut self, state: MonitorState) {
        self.view.polled = true;
        if let Some(error) = state.error {
            self.view.last_error = Some((error, history::timestamp()));
        }
        match state.reading {
            None => {
                self.view.connected = false;
                self.view.remaining_runtime = None;
                self.view.history.mark_gap();
            }
            Some(reading) => {
                let battery = &reading.battery;
                let threshold = self.view.settings.warning_percent;
                if battery.charging || warning_recovered(battery.percentage, threshold) {
                    self.low_battery_warned = false;
                }
                self.view
                    .history
                    .record(battery, self.view.settings.interval());
                self.view.remaining_runtime = self.view.history.remaining_runtime();
                match self.view.history.checkpoint() {
                    Ok(true) => self.view.history_error = None,
                    Ok(false) => {}
                    Err(error) => {
                        self.view.history_error = Some(format!(
                            "Akkuverlauf konnte nicht gespeichert werden: {error}"
                        ));
                    }
                }
                self.view.reading = Some(reading);
                self.view.connected = true;
            }
        }
        self.update_tray();
        self.warn_if_low();
    }

    fn warn_if_low(&mut self) {
        if let Some(reading) = &self.view.reading
            && self.view.connected
            && !self.low_battery_warned
            && !reading.battery.charging
            && self.view.settings.warning_percent > 0
            && reading.battery.percentage <= self.view.settings.warning_percent
        {
            let percent = reading.battery.percentage;
            if let Some(tray) = &self.tray {
                self.low_battery_warned = icon::notify_low_battery(tray, icon::TRAY_GUID, percent);
            } else {
                let state = icon::IconState {
                    percentage: Some(percent),
                    ..Default::default()
                };
                self.warning_tray = None;
                if let Ok(tray_icon) = icon::create_icon(state)
                    && let Ok(tray) = TrayIconBuilder::new()
                        .with_guid(icon::WARNING_GUID)
                        .with_tooltip("NZXT Lift Elite · Niedriger Akkustand")
                        .with_icon(tray_icon)
                        .build()
                {
                    self.low_battery_warned =
                        icon::notify_low_battery(&tray, icon::WARNING_GUID, percent);
                    self.warning_tray = Some((tray, Instant::now()));
                }
            }
        }
    }

    fn show_tray(&mut self) -> io::Result<()> {
        if self.tray.is_none() {
            self.tray = Some(
                TrayIconBuilder::new()
                    .with_menu(Box::new(self.menu.clone()))
                    .with_menu_on_left_click(false)
                    .with_tooltip(STARTUP_TOOLTIP)
                    .with_icon(
                        icon::create_icon(icon::IconState::default()).map_err(io::Error::other)?,
                    )
                    .with_guid(icon::TRAY_GUID)
                    .build()
                    .map_err(io::Error::other)?,
            );
            self.view.tray_visible = true;
            self.tray_icon_state = icon::IconState::default();
            self.tray_tooltip = STARTUP_TOOLTIP.to_owned();
            self.update_tray();
            self.warn_if_low();
        }
        Ok(())
    }

    fn update_tray(&mut self) {
        let Some(tray) = &self.tray else { return };
        let battery = self.view.reading.as_ref().map(|reading| &reading.battery);
        let icon_state = icon::IconState {
            percentage: battery.map(|battery| battery.percentage),
            charging: self.view.connected && battery.is_some_and(|battery| battery.charging),
            stale: !self.view.connected && battery.is_some(),
        };
        if icon_state != self.tray_icon_state
            && let Ok(icon) = icon::create_icon(icon_state)
            && tray.set_icon(Some(icon)).is_ok()
        {
            self.tray_icon_state = icon_state;
        }

        let battery_label = match icon_state.percentage {
            Some(percent) if icon_state.stale => format!("Akku: zuletzt {percent} %"),
            Some(percent) if icon_state.charging => format!("Akku: {percent} % · Lädt"),
            Some(percent) => format!("Akku: {percent} %"),
            None if !self.view.polled => "Akku: Wird abgefragt …".to_owned(),
            None => "Akku: Nicht verbunden".to_owned(),
        };
        if self.battery_item.text() != battery_label {
            self.battery_item.set_text(battery_label);
        }

        let tooltip = match &self.view.reading {
            Some(reading) if self.view.connected => {
                let battery = &reading.battery;
                let charging_label = if battery.charging { " · Lädt" } else { "" };
                let runtime = self
                    .view
                    .remaining_runtime
                    .map_or_else(String::new, |time| {
                        format!("\nRestzeit: {}", ui::runtime_label(time))
                    });
                format!(
                    "NZXT Lift Elite\nAkku: {} %{}{runtime}\nSpannung: {} mV\n{}",
                    battery.percentage, charging_label, battery.voltage_mv, reading.connection,
                )
            }
            Some(reading) => format!(
                "NZXT Lift Elite · Nicht verbunden\nZuletzt {} %",
                reading.battery.percentage,
            ),
            None if !self.view.polled => STARTUP_TOOLTIP.to_owned(),
            None => "NZXT Lift Elite · Nicht verbunden".to_owned(),
        };
        if tooltip != self.tray_tooltip && tray.set_tooltip(Some(&tooltip)).is_ok() {
            self.tray_tooltip = tooltip;
        }
    }
}

impl Drop for BatteryMonitor {
    fn drop(&mut self) {
        if let Some((commands, worker)) = self.worker.take() {
            drop(commands);
            let _ = worker.join();
        }
        if let Err(error) = self.view.history.save() {
            eprintln!("Akkuverlauf konnte nicht gespeichert werden: {error}");
        }
    }
}

fn warning_recovered(percentage: u16, threshold: u16) -> bool {
    percentage > threshold && percentage >= threshold.saturating_add(5).min(100)
}

#[cfg(test)]
mod tests {
    use super::warning_recovered;

    #[test]
    fn warning_rearms_after_recovery_above_a_hysteresis_band() {
        assert!(!warning_recovered(16, 15));
        assert!(!warning_recovered(19, 15));
        assert!(warning_recovered(20, 15));
        assert!(warning_recovered(100, 98));
        assert!(!warning_recovered(100, 100));
    }
}
