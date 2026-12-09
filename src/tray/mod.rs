mod battery;
pub mod client;
mod device;
mod history;
mod icon;
mod settings;
pub mod system;
mod ui;

use device::{MonitorCommand, MonitorState, Reading};
use eframe::egui;
use history::History;
use settings::Settings;
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN,
};

const STARTUP_TOOLTIP: &str = "NZXT Lift Elite · Gerätesuche";

struct BatteryApp {
    receiver: Receiver<MonitorState>,
    commands: Sender<MonitorCommand>,
    tray_clicks: Receiver<()>,
    menu_events: Receiver<MenuEvent>,
    reading: Option<Reading>,
    connected: bool,
    polled: bool,
    last_error: Option<(String, Instant)>,
    history: History,
    remaining_runtime: Option<Duration>,
    history_error: Option<String>,
    controls: Receiver<u8>,
    tray: Option<TrayIcon>,
    menu: Menu,
    tray_icon_state: icon::IconState,
    tray_tooltip: String,
    battery_item: MenuItem,
    refresh_item: MenuItem,
    settings_item: MenuItem,
    quit_item: MenuItem,
    visible: bool,
    hide_after_first_frame: bool,
    first_open: bool,
    painted: bool,
    quitting: bool,
    settings: Settings,
    settings_panel: ui::SettingsPanel,
    show_settings: bool,
    low_battery_warned: bool,
}

impl BatteryApp {
    fn set_visible(&mut self, ctx: &egui::Context, visible: bool) {
        if visible && std::mem::take(&mut self.first_open) {
            let position = egui::ViewportCommand::center_on_screen(ctx)
                .unwrap_or(egui::ViewportCommand::OuterPosition(egui::pos2(32.0, 32.0)));
            ctx.send_viewport_cmd(position);
        }
        self.visible = visible;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(visible));
        if visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn set_state(&mut self, state: MonitorState) {
        self.polled = true;
        if let Some(error) = state.error {
            self.last_error = Some((error, Instant::now()));
        }
        match state.reading {
            None => {
                self.connected = false;
                self.remaining_runtime = None;
                self.history.mark_gap();
            }
            Some(reading) => {
                let battery = &reading.battery;
                let threshold = self.settings.warning_percent;
                if battery.charging || warning_recovered(battery.percentage, threshold) {
                    self.low_battery_warned = false;
                }
                self.history.record(battery, self.settings.interval());
                self.remaining_runtime = self.history.remaining_runtime();
                match self.history.checkpoint() {
                    Ok(true) => self.history_error = None,
                    Ok(false) => {}
                    Err(error) => {
                        self.history_error = Some(format!(
                            "Akkuverlauf konnte nicht gespeichert werden: {error}"
                        ));
                    }
                }
                self.reading = Some(reading);
                self.connected = true;
            }
        }
        let mut output = std::io::stdout().lock();
        if let Some(reading) = self.reading.as_ref().filter(|_| self.connected) {
            let battery = &reading.battery;
            let runtime = self
                .remaining_runtime
                .map_or_else(|| "-".to_owned(), |time| time.as_secs().to_string());
            let _ = writeln!(
                output,
                "{} {} {} {} {}",
                battery.percentage,
                u8::from(battery.charging),
                battery.voltage_mv,
                runtime,
                reading.connection,
            );
        } else {
            let _ = writeln!(output, "-");
        }
        self.update_tray();
        self.warn_if_low();
    }

    fn warn_if_low(&mut self) {
        if let (Some(icon), Some(reading)) = (&self.tray, &self.reading)
            && self.connected
            && !self.low_battery_warned
            && !reading.battery.charging
            && self.settings.warning_percent > 0
            && reading.battery.percentage <= self.settings.warning_percent
        {
            self.low_battery_warned = icon::notify_low_battery(icon, reading.battery.percentage);
        }
    }

    fn show_tray(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if self.tray.is_none() {
            self.tray = Some(
                TrayIconBuilder::new()
                    .with_menu(Box::new(self.menu.clone()))
                    .with_menu_on_left_click(false)
                    .with_tooltip(STARTUP_TOOLTIP)
                    .with_icon(icon::create_icon(icon::IconState::default())?)
                    .with_guid(icon::TRAY_GUID)
                    .build()?,
            );
            self.tray_icon_state = icon::IconState::default();
            self.tray_tooltip = STARTUP_TOOLTIP.to_owned();
            self.update_tray();
            self.warn_if_low();
        }
        Ok(())
    }

    fn update_tray(&mut self) {
        let Some(tray) = &self.tray else { return };
        let battery = self.reading.as_ref().map(|reading| &reading.battery);
        let icon_state = icon::IconState {
            percentage: battery.map(|battery| battery.percentage),
            charging: self.connected && battery.is_some_and(|battery| battery.charging),
            stale: !self.connected && battery.is_some(),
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
            None if !self.polled => "Akku: Wird abgefragt …".to_owned(),
            None => "Akku: Nicht verbunden".to_owned(),
        };
        if self.battery_item.text() != battery_label {
            self.battery_item.set_text(battery_label);
        }

        let tooltip = match &self.reading {
            Some(reading) if self.connected => {
                let battery = &reading.battery;
                let charging_label = if battery.charging { " · Lädt" } else { "" };
                let runtime = self.remaining_runtime.map_or_else(String::new, |time| {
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
            None if !self.polled => STARTUP_TOOLTIP.to_owned(),
            None => "NZXT Lift Elite · Nicht verbunden".to_owned(),
        };
        if tooltip != self.tray_tooltip && tray.set_tooltip(Some(&tooltip)).is_ok() {
            self.tray_tooltip = tooltip;
        }
    }
}

impl eframe::App for BatteryApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe shows the root window after its first render.
        if self.painted && std::mem::take(&mut self.hide_after_first_frame) && !self.visible {
            self.set_visible(ctx, false);
        }
        if !self.quitting && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.set_visible(ctx, false);
        }
        loop {
            match self.controls.try_recv() {
                Ok(b'o') => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    self.set_visible(ctx, true);
                }
                Ok(b'r') => {
                    let _ = self.commands.send(MonitorCommand::Refresh);
                }
                Ok(b'1') => {
                    if let Err(error) = self.show_tray() {
                        self.last_error = Some((
                            format!("Akkusymbol konnte nicht angezeigt werden: {error}"),
                            Instant::now(),
                        ));
                    }
                }
                Ok(b'0') => {
                    self.tray.take();
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = self.history.save();
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            }
        }
        while let Ok(state) = self.receiver.try_recv() {
            self.set_state(state);
        }
        while self.tray_clicks.try_recv().is_ok() {
            self.set_visible(ctx, !self.visible);
        }
        while let Ok(event) = self.menu_events.try_recv() {
            if event.id == self.quit_item.id() {
                if let Err(error) = self.history.save() {
                    eprintln!("Akkuverlauf konnte nicht gespeichert werden: {error}");
                }
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if event.id == self.settings_item.id() {
                self.show_settings = true;
                self.set_visible(ctx, true);
            } else if event.id == self.refresh_item.id() {
                let _ = self.commands.send(MonitorCommand::Refresh);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.painted {
            self.painted = true;
            if !self.visible {
                ui.ctx().request_repaint();
            }
        }
        egui::Frame::NONE.inner_margin(16).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui::draw_ui(
                        ui,
                        self.reading.as_ref(),
                        self.connected,
                        self.polled,
                        self.settings.interval_seconds,
                        self.remaining_runtime,
                    );
                    ui::draw_history(ui, &self.history);
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Jetzt aktualisieren").clicked() {
                            let _ = self.commands.send(MonitorCommand::Refresh);
                        }
                        ui.toggle_value(&mut self.show_settings, "Einstellungen");
                    });
                    if self.show_settings {
                        if let Some(settings) = self.settings_panel.draw(ui, self.settings) {
                            if self.settings.warning_percent != settings.warning_percent {
                                self.low_battery_warned = false;
                            }
                            self.settings = settings;
                            let _ = self
                                .commands
                                .send(MonitorCommand::SetInterval(settings.interval()));
                        }
                        ui::draw_diagnostics(
                            ui,
                            self.reading.as_ref(),
                            self.last_error.as_ref(),
                            self.history_error.as_deref(),
                        );
                    }
                });
        });
    }
}

pub const ARG: &str = "--battery-tray";
pub use ui::{run_history_demo, runtime_label};

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (history, history_error) = match History::load() {
        Ok(history) => (history, None),
        Err(error) => (
            History::default(),
            Some(format!("Akkuverlauf konnte nicht geladen werden: {error}")),
        ),
    };
    let (settings, load_error) = match Settings::load() {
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
    let settings_item = MenuItem::new("Einstellungen", true, None);
    let quit_item = MenuItem::new("Beenden", true, None);
    menu.append(&battery_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&refresh_item)?;
    menu.append(&settings_item)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&quit_item)?;

    // eframe forces the root window visible after the first paint. Keep it
    // outside the virtual desktop until an explicit request opens it.
    let desktop_right =
        unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([420.0, 460.0])
            .with_min_inner_size([320.0, 260.0])
            .with_always_on_top()
            .with_position([desktop_right as f32 + 100.0, 32.0])
            .with_active(false)
            .with_taskbar(false)
            .with_visible(false),
        ..Default::default()
    };

    eframe::run_native(
        "NZXT Battery Monitor",
        options,
        Box::new(move |cc| {
            let (tx, receiver) = mpsc::channel();
            let (commands, command_rx) = mpsc::channel();
            let (tray_tx, tray_clicks) = mpsc::channel();
            let (menu_tx, menu_events) = mpsc::channel();
            let ctx = cc.egui_ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |event| {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) && tray_tx.send(()).is_ok()
                {
                    ctx.request_repaint();
                }
            }));
            let ctx = cc.egui_ctx.clone();
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event| {
                if menu_tx.send(event).is_ok() {
                    ctx.request_repaint();
                }
            })));
            let ctx = cc.egui_ctx.clone();
            device::start_monitor(tx, command_rx, settings.interval(), move || {
                ctx.request_repaint();
            });
            let ctx = cc.egui_ctx.clone();
            let (control, controls) = mpsc::channel();
            std::thread::spawn(move || {
                let mut input = std::io::stdin().lock();
                while let Ok(bytes) = input.fill_buf() {
                    if bytes.is_empty() {
                        break;
                    }
                    for &byte in bytes {
                        if control.send(byte).is_err() {
                            return;
                        }
                    }
                    let count = bytes.len();
                    input.consume(count);
                    ctx.request_repaint();
                }
                drop(control);
                ctx.request_repaint();
            });
            Ok(Box::new(BatteryApp {
                receiver,
                commands,
                tray_clicks,
                menu_events,
                reading: None,
                connected: false,
                polled: false,
                last_error: None,
                history,
                remaining_runtime: None,
                history_error,
                controls,
                tray: None,
                menu,
                tray_icon_state: icon::IconState::default(),
                tray_tooltip: STARTUP_TOOLTIP.to_owned(),
                battery_item,
                refresh_item,
                settings_item,
                quit_item,
                visible: false,
                hide_after_first_frame: true,
                first_open: true,
                painted: false,
                quitting: false,
                settings,
                settings_panel: ui::SettingsPanel::new(settings, load_error),
                show_settings: false,
                low_battery_warned: false,
            }))
        }),
    )?;

    Ok(())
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
