use super::native::{self, Layout, Theme, get_text, set_text};
use crate::tray::{
    BatteryView,
    history::{self, History},
    settings::{INTERVAL_SECONDS, Settings},
};
use std::io;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;

const HISTORY_PANEL: [i32; 4] = [24, 340, 876, 185];
const SETTINGS_PANEL: [i32; 4] = [24, 537, 876, 157];
const DIAGNOSTICS_PANEL: [i32; 4] = [24, 706, 876, 150];
pub const BOTTOM: i32 = DIAGNOSTICS_PANEL[1] + DIAGNOSTICS_PANEL[3];
const GRAPH: [i32; 4] = [100, 397, 780, 90];
const CHARGING: u32 = u32::from_le_bytes([75, 211, 145, 0]);

pub struct Controls {
    pub refresh: HWND,
    pub save: HWND,
    pub background: HWND,
    warning: HWND,
    interval: HWND,
    settings_status: HWND,
    graph_status: HWND,
    graph_legend: HWND,
    graph_start: HWND,
    graph_end: HWND,
    measurement: HWND,
    device_error: HWND,
    history_error: HWND,
}

impl Controls {
    pub fn create(layout: &mut Layout, theme: &Theme) -> io::Result<Self> {
        let refresh = layout.button(
            "Jetzt aktualisieren",
            [670, 119, 210, 34],
            theme.normal,
            false,
        )?;
        layout.label(
            "Im Hintergrund überwachen",
            [468, 284, 300, 24],
            theme.normal,
        )?;
        let background = layout.button("Aus", [780, 276, 100, 34], theme.normal, false)?;
        layout.label(
            "Akkuverlauf · 24 Stunden",
            [44, 354, 300, 28],
            theme.heading,
        )?;
        let graph_status = layout.label(
            "Noch keine Messwerte im Verlauf",
            [356, 358, 300, 24],
            theme.small,
        )?;
        let graph_legend = layout.label("", [730, 358, 150, 25], theme.small)?;
        let graph_start = layout.label("", [100, 496, 125, 22], theme.small)?;
        let graph_end = layout.label("", [840, 496, 40, 22], theme.small)?;

        layout.label("Akkuüberwachung", [44, 552, 240, 28], theme.heading)?;
        let settings_status = layout.label("", [300, 550, 580, 40], theme.small)?;
        layout.label("Akkuwarnung (%)", [44, 607, 150, 24], theme.normal)?;
        let warning = layout.framed_edit("", [204, 600, 80, 32], theme.normal, true)?;
        layout.label(
            "0 % deaktiviert die Warnung",
            [44, 644, 265, 24],
            theme.small,
        )?;
        layout.label("Abfrageintervall (s)", [344, 607, 160, 24], theme.normal)?;
        let interval = layout.framed_edit("", [514, 600, 80, 32], theme.normal, true)?;
        layout.label("5 bis 300 Sekunden", [344, 644, 250, 24], theme.small)?;
        let save = layout.button("Speichern", [752, 599, 128, 34], theme.normal, true)?;

        layout.label("Diagnose", [44, 721, 240, 28], theme.heading)?;
        let measurement = layout.label("", [44, 757, 836, 22], theme.small)?;
        let device_error = layout.label("", [44, 781, 836, 42], theme.small)?;
        let history_error = layout.label("", [44, 826, 836, 24], theme.small)?;
        Ok(Self {
            refresh,
            save,
            background,
            warning,
            interval,
            settings_status,
            graph_status,
            graph_legend,
            graph_start,
            graph_end,
            measurement,
            device_error,
            history_error,
        })
    }

    pub fn load_settings(&self, settings: Settings) {
        set_text(self.warning, &settings.warning_percent.to_string());
        set_text(self.interval, &settings.interval_seconds.to_string());
    }

    pub fn set_settings_status(&self, status: &str) {
        set_text(self.settings_status, status);
    }

    pub fn read_settings(&self) -> io::Result<Settings> {
        let warning_percent = get_text(self.warning)
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|value| *value <= 100)
            .ok_or_else(|| io::Error::other("Akkuwarnung muss zwischen 0 und 100 % liegen."))?;
        let interval_seconds = get_text(self.interval)
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|value| INTERVAL_SECONDS.contains(value))
            .ok_or_else(|| {
                io::Error::other("Abfrageintervall muss zwischen 5 und 300 s liegen.")
            })?;
        Ok(Settings {
            warning_percent,
            interval_seconds,
        })
    }

    pub fn update(&self, monitor: Option<&BatteryView>) {
        let now = history::timestamp();
        let samples = monitor
            .into_iter()
            .flat_map(|monitor| monitor.history.samples_in_window(now));
        let has_samples = samples.clone().next().is_some();
        let has_charging = samples.clone().any(|sample| sample.charging);
        for (control, value) in [
            (
                self.graph_status,
                if has_samples {
                    ""
                } else {
                    "Noch keine Messwerte im Verlauf"
                },
            ),
            (
                self.graph_legend,
                if has_charging {
                    "Grün · Ladephasen"
                } else {
                    ""
                },
            ),
            (
                self.graph_start,
                if has_samples { "Vor 24 Std." } else { "" },
            ),
            (self.graph_end, if has_samples { "Jetzt" } else { "" }),
            (
                self.history_error,
                monitor
                    .and_then(|m| m.history_error.as_deref())
                    .unwrap_or(""),
            ),
        ] {
            if get_text(control) != value {
                set_text(control, value);
            }
        }
        let measurement = monitor
            .and_then(|m| m.measured_at().zip(m.battery()))
            .map_or_else(
                || "Noch keine erfolgreiche Messung in dieser Sitzung".into(),
                |(at, battery)| {
                    format!(
                        "Letzte erfolgreiche Messung vor {} · {}",
                        elapsed(at),
                        battery.connection
                    )
                },
            );
        if get_text(self.measurement) != measurement {
            set_text(self.measurement, &measurement);
        }
        let error = monitor.and_then(|m| m.last_error.as_ref()).map_or_else(
            || "Bisher kein Gerätefehler".into(),
            |(error, at)| {
                format!(
                    "Letzter Gerätefehler vor {}\r\n{}",
                    elapsed(*at),
                    error.replace('\n', " · ")
                )
            },
        );
        if get_text(self.device_error) != error {
            set_text(self.device_error, &error);
        }
    }
}

fn elapsed(at: u64) -> String {
    let seconds = history::timestamp().saturating_sub(at);
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{} min", seconds / 60)
    }
}

pub fn paint(dc: HDC, theme: &Theme, x: i32, scroll: i32, history: Option<&History>) {
    for y in [174, 258] {
        native::draw_divider(dc, x + 44, y - scroll, 836);
    }
    for [left, top, width, height] in [HISTORY_PANEL, SETTINGS_PANEL, DIAGNOSTICS_PANEL] {
        native::draw_panel(dc, x + left, top - scroll, width, height);
    }
    let Some(history) = history else { return };
    let now = history::timestamp();
    let samples = history.samples_in_window(now);
    if samples.clone().next().is_none() {
        return;
    }
    let start = now.saturating_sub(history::WINDOW_SECONDS);
    let [left, top, width, height] = GRAPH;
    let (left, top) = (left + x, top - scroll);
    for (level, label) in [(0, "100 %"), (height / 2, "50 %"), (height, "0 %")] {
        super::system::text(
            dc,
            theme.small,
            native::MUTED,
            [x + 44, top + level - 10, 46, 20],
            DT_RIGHT,
            label,
        );
        native::draw_divider(dc, left, top + level, width);
    }
    let mut previous = None;
    unsafe {
        let dc_state = SaveDC(dc);
        SelectObject(dc, GetStockObject(DC_PEN));
        let brush = GetStockObject(DC_BRUSH);
        for sample in samples {
            let x = left
                + ((sample.time - start) * (width - 1) as u64 / history::WINDOW_SECONDS) as i32;
            let y = top + height - i32::from(sample.percentage) * height / 100;
            let color = if sample.charging {
                CHARGING
            } else {
                native::ACCENT
            };
            if let Some((last_x, last_y, last_charging)) = previous
                && sample.continues
                && last_charging == sample.charging
            {
                SetDCPenColor(dc, color);
                MoveToEx(dc, last_x, last_y, std::ptr::null_mut());
                LineTo(dc, x, y);
            }
            SetDCBrushColor(dc, color);
            FillRect(
                dc,
                &RECT {
                    left: x - 1,
                    top: y - 1,
                    right: x + 2,
                    bottom: y + 2,
                },
                brush,
            );
            previous = Some((x, y, sample.charging));
        }
        RestoreDC(dc, dc_state);
    }
}
