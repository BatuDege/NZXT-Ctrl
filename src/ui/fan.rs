use super::{Layout, Tab, Theme, Window, get_text, native, set_text, system};
use crate::fans::{FAN_CHANNELS, FanMode, FanSettings, FanStatus};
use crate::profiles::Profiles;
use std::cell::{Cell, RefCell};
use std::io;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::EM_SETCUEBANNER;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const FAN_READ_INTERVAL: Duration = Duration::from_secs(3);
const TEMPERATURE_MAX_AGE: Duration = Duration::from_secs(12);

pub(super) const LIST_WIDTH: i32 = 388;
pub(super) const ROW_HEIGHT: i32 = 80;
const EDITOR_PANEL: [i32; 4] = [428, super::FAN_TOP, 472, 465];

fn mode_label(mode: FanMode) -> &'static str {
    match mode {
        FanMode::Manual => "Manuell",
        FanMode::Cpu => "CPU-Kurve",
        FanMode::Gpu => "GPU-Kurve",
    }
}

pub(super) struct FanRow {
    pub top: i32,
    pub channel: u8,
    pub key: String,
    pub name: HWND,
    pub select: HWND,
    pub settings: Cell<Option<FanSettings>>,
    draft: RefCell<Option<FanDraft>>,
    mode: HWND,
    status: HWND,
}

impl FanRow {
    pub fn create(
        layout: &mut Layout,
        theme: &Theme,
        device_id: &str,
        channel: u8,
        y: i32,
        profiles: &Profiles,
    ) -> io::Result<Self> {
        let key = crate::fan_agent::channel_key(device_id, channel);
        let settings = profiles
            .fans
            .get(&key)
            .copied()
            .filter(|value| value.valid());
        let select = layout.button(
            &format!("{channel:02}"),
            [44, y, 42, 30],
            theme.normal,
            false,
        )?;
        layout.label("Name", [44, y + 39, 44, 21], theme.small)?;
        let name = layout.framed_edit(
            profiles.names.get(&key).map(String::as_str).unwrap_or(""),
            [94, y + 35, 298, 28],
            theme.normal,
            false,
        )?;
        let placeholder = native::wide(&format!("Lüfter {channel:02}"));
        unsafe { SendMessageW(name, EM_SETCUEBANNER, 0, placeholder.as_ptr() as isize) };
        let status = layout.label("—", [106, y + 5, 184, 22], theme.small)?;
        let mode = layout.label(
            settings.map_or("—", |value| mode_label(value.mode)),
            [302, y + 5, 90, 22],
            theme.small,
        )?;
        Ok(Self {
            top: y,
            channel,
            key,
            name,
            select,
            settings: Cell::new(settings),
            draft: RefCell::new(None),
            mode,
            status,
        })
    }

    pub fn set_settings(&self, settings: FanSettings) {
        self.settings.set(Some(settings));
        set_text(self.mode, mode_label(settings.mode));
    }
}

struct FanDraft {
    mode: FanMode,
    duty: String,
    points: [(String, String); 4],
}

impl From<FanSettings> for FanDraft {
    fn from(settings: FanSettings) -> Self {
        Self {
            mode: settings.mode,
            duty: settings.manual_duty.to_string(),
            points: settings
                .points
                .map(|(temp, duty)| (temp.to_string(), duty.to_string())),
        }
    }
}

pub(super) struct FanEditor {
    layout: Layout,
    manual_layout: Layout,
    curve_layout: Layout,
    pub selected: Cell<HWND>,
    top: Cell<i32>,
    title: HWND,
    target: HWND,
    pub mode: HWND,
    pub apply: HWND,
    duty: HWND,
    points: [(HWND, HWND); 4],
}

impl FanEditor {
    pub fn create(parent: HWND, theme: &Theme) -> io::Result<Self> {
        let mut layout = Layout::new(parent, true);
        let mut manual_layout = Layout::new(parent, true);
        let mut curve_layout = Layout::new(parent, true);
        let [x, y, ..] = EDITOR_PANEL;
        let title = layout.label("", [x + 20, y + 16, 432, 29], theme.heading)?;
        let target = layout.label("", [x + 20, y + 49, 432, 24], theme.small)?;
        layout.label("Steuerung", [x + 20, y + 88, 85, 24], theme.normal)?;
        let mode = layout.choices(
            &["Manuell", "CPU-Kurve", "GPU-Kurve"],
            [x + 114, y + 84, 150, 120],
            theme.normal,
        )?;
        manual_layout.label("Sollwert (%)", [x + 20, y + 134, 92, 24], theme.normal)?;
        let duty = manual_layout.framed_edit("", [x + 114, y + 130, 62, 28], theme.normal, true)?;
        curve_layout.label("Temperatur (°C)", [x + 20, y + 381, 113, 24], theme.small)?;
        curve_layout.label("Sollwert (%)", [x + 20, y + 417, 113, 24], theme.small)?;
        let mut points = [(std::ptr::null_mut(), std::ptr::null_mut()); 4];
        for (index, controls) in points.iter_mut().enumerate() {
            let left = x + 137 + index as i32 * 81;
            curve_layout.label(
                &format!("Punkt {}", index + 1),
                [left + 6, y + 351, 65, 20],
                theme.small,
            )?;
            *controls = (
                curve_layout.framed_edit("", [left, y + 378, 65, 30], theme.normal, true)?,
                curve_layout.framed_edit("", [left, y + 414, 65, 30], theme.normal, true)?,
            );
        }
        let apply = layout.button("Setzen", [x + 344, y + 79, 108, 34], theme.normal, true)?;
        let editor = Self {
            layout,
            manual_layout,
            curve_layout,
            selected: Cell::new(std::ptr::null_mut()),
            top: Cell::new(y),
            title,
            target,
            mode,
            apply,
            duty,
            points,
        };
        editor.show(false);
        Ok(editor)
    }

    pub fn selected_mode(&self) -> FanMode {
        match unsafe { SendMessageW(self.mode, CB_GETCURSEL, 0, 0) } {
            1 => FanMode::Cpu,
            2 => FanMode::Gpu,
            _ => FanMode::Manual,
        }
    }

    pub fn show(&self, visible: bool) {
        self.layout.show(visible);
        let manual = self.selected_mode() == FanMode::Manual;
        self.manual_layout.show(visible && manual);
        self.curve_layout.show(visible && !manual);
    }

    pub fn panel(&self) -> [i32; 4] {
        let mut panel = EDITOR_PANEL;
        panel[1] = self.top.get();
        if self.selected_mode() == FanMode::Manual {
            panel[3] = 176;
        }
        panel
    }

    pub fn position(&self, left: i32, scroll: i32) {
        let scroll = scroll - (self.top.get() - EDITOR_PANEL[1]);
        self.layout.position(left, scroll);
        self.manual_layout.position(left, scroll);
        self.curve_layout.position(left, scroll);
    }

    fn draft(&self) -> FanDraft {
        FanDraft {
            mode: self.selected_mode(),
            duty: get_text(self.duty),
            points: self
                .points
                .map(|(temp, duty)| (get_text(temp), get_text(duty))),
        }
    }

    pub fn select<'a>(&self, mut rows: impl Iterator<Item = &'a FanRow>, fan: &FanRow, top: i32) {
        let previous = self.selected.replace(fan.select);
        if previous == fan.select {
            return;
        }
        self.top.set(top);
        if let Some(old) = rows.find(|row| row.select == previous) {
            *old.draft.borrow_mut() = Some(self.draft());
            native::set_primary(old.select, false);
            unsafe { InvalidateRect(old.select, std::ptr::null(), 0) };
        }
        native::set_primary(fan.select, true);
        unsafe { InvalidateRect(fan.select, std::ptr::null(), 0) };
        let draft = fan
            .draft
            .borrow_mut()
            .take()
            .unwrap_or_else(|| fan.settings.get().unwrap_or_default().into());
        self.show_title(fan);
        unsafe { SendMessageW(self.mode, CB_SETCURSEL, draft.mode as usize, 0) };
        set_text(self.duty, &draft.duty);
        for ((temp, duty), (temp_text, duty_text)) in self.points.into_iter().zip(draft.points) {
            set_text(temp, &temp_text);
            set_text(duty, &duty_text);
        }
    }

    pub fn show_title(&self, fan: &FanRow) {
        let name = get_text(fan.name);
        let title = if name.trim().is_empty() {
            format!("Lüfter {:02}", fan.channel)
        } else {
            format!("Lüfter {:02} · {}", fan.channel, name.trim())
        };
        set_text(self.title, &title);
    }

    pub fn edits_curve(&self, source: HWND) -> bool {
        self.points
            .iter()
            .any(|&(temp, duty)| source == temp || source == duty)
    }

    pub fn edited_settings(&self, fan: &FanRow) -> io::Result<FanSettings> {
        let mut settings = fan.settings.get().unwrap_or_default();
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
                "Temperaturen müssen steigen (0–110 °C). Prozentwerte dürfen gleich bleiben oder steigen (0–100 %)."
            };
            return Err(io::Error::other(format!(
                "Lüfter {:02} – {hint}",
                fan.channel
            )));
        }
        Ok(settings)
    }

    fn show_target(&self, settings: Option<FanSettings>, temperature: Option<f64>) {
        let text = if let Some(settings) = settings {
            let duty = settings.duty(temperature);
            match (settings.mode, temperature) {
                (FanMode::Manual, _) => format!("Gespeichert · Sollwert {duty} %"),
                (mode, temperature) => {
                    let sensor = if mode == FanMode::Cpu { "CPU" } else { "GPU" };
                    match temperature {
                        Some(temp) => format!("{sensor} {temp:.1} °C · Sollwert {duty} %"),
                        None => format!("{sensor}-Temperatur fehlt · {duty} % angefordert"),
                    }
                }
            }
        } else {
            "Keine Steuerung gespeichert".into()
        };
        if get_text(self.target) != text {
            set_text(self.target, &text);
        }
    }
}

fn draw_curve(
    dc: HDC,
    theme: &Theme,
    x: i32,
    y: i32,
    settings: FanSettings,
    temperature: Option<f64>,
    preview: bool,
) {
    let left = x + 60;
    let right = x + 439;
    let top = y + 161;
    let bottom = y + 299;
    let point = |temp: f64, duty: u8| POINT {
        x: left + (temp.clamp(0.0, 110.0) * f64::from(right - left) / 110.0).round() as i32,
        y: bottom - i32::from(duty) * (bottom - top) / 100,
    };
    let text = |bounds, alignment, value| {
        system::text(dc, theme.small, native::MUTED, bounds, alignment, value);
    };
    let caption = match temperature {
        Some(temp) => format!("{temp:.1} °C · {} %", settings.duty(Some(temp))),
        None => "Temperatur nicht verfügbar".into(),
    };
    text(
        [x + 20, y + 125, 170, 24],
        DT_LEFT,
        if preview {
            "Kurvenvorschau"
        } else {
            "Lüfterkurve"
        },
    );
    text([x + 194, y + 125, 258, 24], DT_RIGHT, &caption);

    unsafe {
        let grid = CreatePen(PS_SOLID, 1, native::BORDER);
        let old_pen = SelectObject(dc, grid);
        for (duty, label) in [
            (0, "0 %"),
            (25, "25 %"),
            (50, "50 %"),
            (75, "75 %"),
            (100, "100 %"),
        ] {
            let line = point(0.0, duty).y;
            MoveToEx(dc, left, line, std::ptr::null_mut());
            LineTo(dc, right + 1, line);
            text([x + 10, line - 10, 43, 20], DT_RIGHT, label);
        }
        for (temp, label) in [
            (0.0, "0"),
            (25.0, "25"),
            (50.0, "50"),
            (75.0, "75"),
            (110.0, "110"),
        ] {
            let line = point(temp, 0).x;
            MoveToEx(dc, line, top, std::ptr::null_mut());
            LineTo(dc, line, bottom + 1);
            text([line - 18, bottom + 4, 36, 20], DT_CENTER, label);
        }
        text(
            [left, bottom + 24, right - left, 20],
            DT_CENTER,
            "Temperatur (°C)",
        );

        let curve = CreatePen(PS_SOLID, 2, native::ACCENT);
        SelectObject(dc, curve);
        let nodes = settings
            .points
            .map(|(temp, duty)| point(f64::from(temp), duty));
        let line = [
            point(0.0, settings.points[0].1),
            nodes[0],
            nodes[1],
            nodes[2],
            nodes[3],
            point(110.0, settings.points[3].1),
        ];
        Polyline(dc, line.as_ptr(), line.len() as i32);
        let brush = CreateSolidBrush(native::PANEL);
        let old_brush = SelectObject(dc, brush);
        for node in nodes {
            Ellipse(dc, node.x - 4, node.y - 4, node.x + 5, node.y + 5);
        }
        let marker = CreateSolidBrush(native::TEXT);
        if let Some(temp) = temperature {
            SelectObject(dc, marker);
            let current = point(temp, settings.duty(Some(temp)));
            Ellipse(
                dc,
                current.x - 6,
                current.y - 6,
                current.x + 7,
                current.y + 7,
            );
        }
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        for object in [grid, curve, brush, marker] {
            DeleteObject(object);
        }
    }
}

struct FanResult {
    id: String,
    status: io::Result<[FanStatus; FAN_CHANNELS as usize]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FanOverview {
    Absent,
    Pending,
    Unavailable {
        busy: bool,
    },
    Measured {
        spinning: usize,
        available: usize,
        total: usize,
        max_rpm: u16,
    },
}

impl FanOverview {
    pub fn labels(self) -> (String, String) {
        match self {
            Self::Absent => ("—".into(), "Kein Lüftercontroller".into()),
            Self::Pending => ("—".into(), "Drehzahl wird gelesen …".into()),
            Self::Unavailable { busy } => (
                "—".into(),
                if busy {
                    "USB belegt"
                } else {
                    "Keine Drehzahldaten"
                }
                .into(),
            ),
            Self::Measured {
                spinning,
                available,
                total,
                max_rpm,
            } => (
                format!("{spinning} / {available}"),
                if available == total {
                    format!("Drehen · max. {max_rpm} U/min")
                } else {
                    format!("Drehen · {available} von {total} lesbar")
                },
            ),
        }
    }

    fn from_results(results: &[FanResult]) -> Self {
        let total = results.len() * usize::from(FAN_CHANNELS);
        let mut available = 0;
        let mut spinning = 0;
        let mut max_rpm = 0;
        for status in results
            .iter()
            .filter_map(|result| result.status.as_ref().ok())
            .flatten()
        {
            available += 1;
            spinning += usize::from(status.rpm > 0);
            max_rpm = max_rpm.max(status.rpm);
        }
        if available > 0 {
            Self::Measured {
                spinning,
                available,
                total,
                max_rpm,
            }
        } else {
            let busy = results.iter().any(|result| {
                result
                    .status
                    .as_ref()
                    .is_err_and(|e| e.raw_os_error() == Some(32))
            });
            Self::Unavailable { busy }
        }
    }
}

pub(super) struct FanPoll {
    receiver: Receiver<Vec<FanResult>>,
    stale: bool,
}

impl Window {
    pub(super) fn needs_fan_temperatures(&self) -> bool {
        self.toolbar.get().is_some_and(|toolbar| {
            !toolbar.fan_editor.selected.get().is_null()
                && toolbar.fan_editor.selected_mode() != FanMode::Manual
        }) || self
            .groups
            .borrow()
            .iter()
            .flat_map(|group| &group.fans)
            .any(|fan| {
                fan.settings
                    .get()
                    .is_some_and(|settings| settings.mode != FanMode::Manual)
            })
    }

    fn fan_temperature(&self, settings: FanSettings) -> Option<f64> {
        let details = self.details.borrow();
        details
            .hardware_sampled
            .filter(|time| time.elapsed() <= TEMPERATURE_MAX_AGE)
            .and_then(|_| {
                settings.temperature(
                    details.hardware.cpu_temperature,
                    details.hardware.gpu_temperature,
                )
            })
    }

    pub(super) fn refresh_fan_editor(&self, parent: HWND) {
        if let Some(toolbar) = self.toolbar.get()
            && let Ok(groups) = self.groups.try_borrow()
            && let Some(fan) = groups
                .iter()
                .flat_map(|group| &group.fans)
                .find(|fan| fan.select == toolbar.fan_editor.selected.get())
        {
            let settings = fan.settings.get();
            toolbar
                .fan_editor
                .show_target(settings, settings.and_then(|s| self.fan_temperature(s)));
            self.invalidate_fan_editor(parent);
        }
    }

    pub(super) fn invalidate_fan_editor(&self, parent: HWND) {
        let Some(toolbar) = self.toolbar.get() else {
            return;
        };
        if self.tab.get() != Tab::Fans || toolbar.fan_editor.selected.get().is_null() {
            return;
        }
        let [x, y, width, height] = toolbar.fan_editor.panel();
        let x = x + self.left.get();
        let y = y - self.scroll.get();
        let area = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        unsafe { InvalidateRect(parent, &area, 0) };
    }

    pub(super) fn paint_fan_editor(&self, dc: HDC) {
        let Some(toolbar) = self.toolbar.get() else {
            return;
        };
        let editor = &toolbar.fan_editor;
        let Ok(groups) = self.groups.try_borrow() else {
            return;
        };
        let Some(fan) = groups
            .iter()
            .flat_map(|group| &group.fans)
            .find(|fan| fan.select == editor.selected.get())
        else {
            return;
        };
        let [x, y, width, height] = editor.panel();
        let x = x + self.left.get();
        let y = y - self.scroll.get();
        native::draw_panel(dc, x, y, width, height);
        if editor.selected_mode() == FanMode::Manual {
            return;
        }
        let Ok(settings) = editor.edited_settings(fan) else {
            system::text(
                dc,
                self.theme.normal,
                native::MUTED,
                [x + 20, y + 136, 432, 192],
                DT_CENTER,
                "Kurvenpunkte prüfen",
            );
            return;
        };
        let temperature = self.fan_temperature(settings);
        let preview = fan.settings.get() != Some(settings);
        draw_curve(dc, &self.theme, x, y, settings, temperature, preview);
    }

    pub(super) fn discard_fan_poll(&self) {
        if let Some(poll) = self.fan_poll.borrow_mut().as_mut() {
            poll.stale = true;
        }
        self.next_fan_poll.set(Instant::now());
    }

    pub(super) fn poll_fans(&self, parent: HWND) {
        let mut pending = self.fan_poll.borrow_mut();
        if let Some(poll) = pending.as_ref() {
            match poll.receiver.try_recv() {
                Ok(results) if !poll.stale => {
                    self.set_fan_overview(parent, FanOverview::from_results(&results));
                    self.show_fan_results(results);
                }
                Err(TryRecvError::Disconnected) if !poll.stale => {
                    self.set_fan_overview(parent, FanOverview::Unavailable { busy: false });
                }
                Ok(_) | Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => return,
            }
            *pending = None;
        }
        let now = Instant::now();
        if now < self.next_fan_poll.get() {
            return;
        }
        if !matches!(self.tab.get(), Tab::Fans | Tab::System) {
            return;
        }
        if self.tab.get() == Tab::Fans {
            self.refresh_fan_editor(parent);
        }
        let jobs: Vec<_> = self
            .groups
            .borrow()
            .iter()
            .filter(|group| !group.fans.is_empty())
            .map(|group| group.device.clone())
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
            self.set_fan_overview(parent, FanOverview::Unavailable { busy: false });
            if self.tab.get() == Tab::Fans {
                self.status("Lüftermessung konnte nicht gestartet werden.");
            }
        }
    }

    fn set_fan_overview(&self, parent: HWND, overview: FanOverview) {
        if self.fan_overview.replace(overview) != overview {
            self.invalidate_system_overview(parent);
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
                    Ok(status) => format!("{} · {} %", status[index].rpm, status[index].duty),
                    Err(error) if error.raw_os_error() == Some(32) => "USB belegt".into(),
                    Err(_) => "Nicht verfügbar".into(),
                };
                set_text(fan.status, &text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::core::w;

    #[test]
    fn fan_overview_counts_only_channels_with_measured_rpm() {
        let results = [
            FanResult {
                id: "readable".into(),
                status: Ok([0, 850, 1200].map(|rpm| FanStatus { rpm, duty: 40 })),
            },
            FanResult {
                id: "busy".into(),
                status: Err(io::Error::from_raw_os_error(32)),
            },
        ];
        let (value, note) = FanOverview::from_results(&results).labels();
        assert_eq!(value, "2 / 3");
        assert!(note.contains("3 von 6 lesbar"));
        assert_eq!(
            FanOverview::from_results(&results[1..]).labels().1,
            "USB belegt"
        );
    }

    #[test]
    fn shared_editor_keeps_unsaved_inputs_with_their_channel() {
        let parent = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                920,
                600,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        assert!(!parent.is_null());
        let theme = Theme::new();
        let mut layout = Layout::new(parent, true);
        let profiles = Profiles::default();
        let rows = [1, 2].map(|channel| {
            FanRow::create(&mut layout, &theme, "test", channel, 250, &profiles).unwrap()
        });
        let editor = FanEditor::create(parent, &theme).unwrap();
        let [first, second] = &rows;
        editor.select(rows.iter(), first, super::super::FAN_TOP);
        unsafe { SendMessageW(editor.mode, CB_SETCURSEL, FanMode::Cpu as usize, 0) };
        let temperature = editor.points[0].0;
        set_text(temperature, "");
        assert!(editor.edited_settings(first).is_err());
        editor.select(rows.iter(), second, super::super::FAN_TOP);
        assert_eq!(
            editor.edited_settings(second).unwrap(),
            FanSettings::default()
        );
        set_text(editor.duty, "65");

        editor.select(rows.iter(), first, super::super::FAN_TOP);
        assert_eq!(editor.selected_mode(), FanMode::Cpu);
        assert_eq!(get_text(temperature), "");
        set_text(temperature, "35");
        assert_eq!(editor.edited_settings(first).unwrap().points[0], (35, 40));
        editor.select(rows.iter(), second, super::super::FAN_TOP);
        assert_eq!(editor.edited_settings(second).unwrap().manual_duty, 65);
        assert!(rows.iter().all(|row| row.settings.get().is_none()));
        unsafe { DestroyWindow(parent) };
    }
}
