mod fan;
mod mouse;
mod native;
mod picker;
mod system;
use crate::tray::{self as battery_tray, system::SystemIcon};
pub(crate) use system::{install_cpu_sensors, uninstall_sensor_service};

use crate::battery_agent;
use crate::hid::{Controller, controllers};
use crate::lighting::Color;
use crate::lighting_startup;
use crate::profiles::{ChannelSettings, Profiles, Setting};
use crate::system_info::{Details, Monitor, READINGS_READY, Readings};
use fan::{FanEditor, FanOverview, FanPoll, FanRow};
use native::{Layout, Theme, WIDTH, get_text, set_text, wide};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::process::Child;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RedrawWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, SetScrollInfo, SetWindowTheme};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{PCWSTR, w};

// Matches the icon resource ID in assets/app-icon.rc.
pub(crate) const APP_ICON_RESOURCE_ID: u16 = 101;
pub(crate) const MAIN_WINDOW_CLASS: PCWSTR = w!("NzxtCtrlWindow");
pub(crate) const FAN_AGENT_PREFERENCE_CHANGED: u32 = WM_APP + 3;
pub(crate) const OPEN_MOUSE: u32 = WM_APP + 4;
const BRIGHTNESS_DELAY_MS: u32 = 350;
const FAN_TIMER_ID: usize = 1;
const BATTERY_TIMER_ID: usize = 2;
const FAN_TIMER_TICK_MS: u32 = 150;
const PROFILE_PANEL: [i32; 4] = [24, 98, 510, 204];
const GLOBAL_PANEL: [i32; 4] = [548, 98, 352, 204];
const DEVICES_TOP: i32 = 356;
const SIDEBAR_WIDTH: i32 = 176;
const FAN_AGENT_PANEL: [i32; 4] = [24, 98, 876, 130];
const FAN_TOP: i32 = 244;
const EMPTY_HEIGHT: i32 = 96;
const CARD_WIDTH: i32 = 876;
const MOUSE_PANEL: [i32; 4] = [24, 98, CARD_WIDTH, 230];

struct Row {
    top: i32,
    height: i32,
    key: String,
    channel: u8,
    name: HWND,
    swatch: HWND,
    brightness: HWND,
    dim: HWND,
    brighten: HWND,
    power: HWND,
    color: Cell<Color>,
    on: Cell<bool>,
    brightness_due: Cell<Option<Instant>>,
}

impl Row {
    fn setting(&self) -> io::Result<Setting> {
        let brightness = get_text(self.brightness)
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|value| *value <= 100)
            .ok_or_else(|| {
                io::Error::other(format!(
                    "RGB {:02} – Helligkeit muss zwischen 0 und 100 liegen.",
                    self.channel
                ))
            })?;
        Ok(Setting {
            color: self.color.get(),
            brightness,
            on: self.on.get(),
        })
    }

    fn show(&self, setting: Setting) {
        self.set_color(setting.color);
        self.set_power(setting.on);
        set_text(self.brightness, &setting.brightness.min(100).to_string());
    }

    fn set_color(&self, color: Color) {
        self.color.set(color);
        native::update_swatch(self.swatch, color);
    }

    fn set_power(&self, on: bool) {
        self.on.set(on);
        native::update_power(self.power, on);
    }

    fn cancel_brightness(&self, parent: HWND) {
        if self.brightness_due.take().is_some() {
            unsafe { KillTimer(parent, self.brightness as usize) };
        }
    }
}

struct Group {
    device: Controller,
    rows: Vec<Row>,
    fans: Vec<FanRow>,
    fan_layout: Layout,
    fan_y: i32,
    fan_height: i32,
    layout: Layout,
    y: i32,
    height: i32,
    color: HWND,
    off: HWND,
}

impl Group {
    fn create(
        parent: HWND,
        theme: &Theme,
        device: Controller,
        y: i32,
        fan_y: i32,
        profiles: &Profiles,
        draft: &ChannelSettings,
    ) -> io::Result<Self> {
        let mut layout = Layout::new(parent, true);
        let mut fan_layout = Layout::new(parent, true);
        let accessories = device.accessories().ok();
        let result = (|| {
            layout.label(device.name, [99, y + 13, 490, 28], theme.heading)?;
            let description = match &accessories {
                Some(ports) => format!(
                    "{} von {} RGB-Ports belegt",
                    ports.iter().filter(|port| !port.is_empty()).count(),
                    device.channels
                ),
                None => format!("{} RGB-Ports · Belegung unbekannt", device.channels),
            };
            layout.label(&description, [99, y + 42, 480, 20], theme.small)?;
            layout.label(
                "Alle Kanäle dieses Controllers",
                [605, y + 11, 271, 20],
                theme.small,
            )?;
            let color =
                layout.button("Farbe wählen", [605, y + 32, 152, 32], theme.normal, false)?;
            let off = layout.button("Alle aus", [767, y + 32, 109, 32], theme.normal, false)?;
            let mut rows = Vec::new();
            let mut row_y = y + 110;
            for channel in 1..=device.channels {
                let port = accessories
                    .as_ref()
                    .map(|ports| ports[usize::from(channel - 1)].as_slice());
                if port.is_some_and(<[u8]>::is_empty) {
                    continue;
                }
                let key = device.lighting_channel_key(channel);
                layout.label(
                    &format!("RGB {channel:02}"),
                    [48, row_y + 7, 75, 24],
                    theme.normal,
                )?;
                let name = layout.framed_edit(
                    profiles.names.get(&key).map(String::as_str).unwrap_or(""),
                    [138, row_y + 4, 310, 26],
                    theme.normal,
                    false,
                )?;
                unsafe {
                    SendMessageW(
                        name,
                        windows_sys::Win32::UI::Controls::EM_SETCUEBANNER,
                        0,
                        w!("Kanal benennen") as isize,
                    )
                };
                if let Some(port) = port {
                    layout.label(
                        &accessory_description(port),
                        [138, row_y + 31, 310, 20],
                        theme.small,
                    )?;
                }
                let center = row_y + if port.is_some() { 8 } else { 0 };
                let swatch = layout.button("", [470, center, 131, 34], theme.normal, false)?;
                let dim = layout.button("−", [618, center + 2, 29, 30], theme.normal, false)?;
                let brightness =
                    layout.framed_edit("", [651, center + 3, 73, 28], theme.normal, true)?;
                let brighten =
                    layout.button("+", [728, center + 2, 29, 30], theme.normal, false)?;
                let power = layout.button("An", [767, center, 109, 34], theme.normal, false)?;
                let row = Row {
                    top: row_y,
                    height: if port.is_some() { 58 } else { 41 },
                    key,
                    channel,
                    name,
                    swatch,
                    brightness,
                    dim,
                    brighten,
                    power,
                    color: Cell::new(Color::DEFAULT),
                    on: Cell::new(true),
                    brightness_due: Cell::new(None),
                };
                row.show(draft.get(&row.key).copied().unwrap_or_default());
                row_y += row.height + 8;
                rows.push(row);
            }
            if rows.is_empty() {
                layout.label(
                    "An diesem Controller ist kein RGB-Gerät angeschlossen.",
                    [48, y + 88, 780, 24],
                    theme.normal,
                )?;
                unsafe {
                    EnableWindow(color, 0);
                    EnableWindow(off, 0);
                }
                row_y = y + 119;
            } else {
                for (title, x, width) in [
                    ("Port", 48, 75),
                    ("Kanalname und Zubehör", 138, 310),
                    ("Farbe", 470, 131),
                    ("Helligkeit (%)", 618, 139),
                    ("An / Aus", 767, 109),
                ] {
                    layout.label(title, [x, y + 84, width, 20], theme.small)?;
                }
            }
            let height = row_y - y + 6;
            let mut fan_height = 0;
            let mut fans = Vec::new();
            let fan_channels = device.fan_channels();
            if fan_channels > 0 {
                fan_layout.label(device.name, [88, fan_y + 18, 310, 29], theme.heading)?;
                let mut row_y = fan_y + 66;
                for channel in 1..=fan_channels {
                    fans.push(FanRow::create(
                        &mut fan_layout,
                        theme,
                        &device.id,
                        channel,
                        row_y,
                        profiles,
                    )?);
                    row_y += fan::ROW_HEIGHT;
                }
                fan_height = row_y - fan_y + 6;
            }
            Ok((rows, fans, height, fan_height, color, off))
        })();
        match result {
            Ok((rows, fans, height, fan_height, color, off)) => Ok(Self {
                device,
                rows,
                fans,
                fan_layout,
                fan_y,
                fan_height,
                layout,
                y,
                height,
                color,
                off,
            }),
            Err(error) => {
                layout.clear();
                fan_layout.clear();
                Err(error)
            }
        }
    }
}

fn accessory_description(ids: &[u8]) -> String {
    let name = |id| match id {
        0x01 => "HUE Strip",
        0x02 => "Aer RGB",
        0x04..=0x06 => "Strip V2",
        0x08 => "Cable Comb",
        0x09..=0x0a => "Underglow",
        0x0b..=0x0c => "Aer RGB 2",
        0x13..=0x14 => "F RGB",
        0x15..=0x16 => "F RGB Duo",
        0x17..=0x19 | 0x1c..=0x1d => "F RGB Core",
        _ => "RGB-Zubehör",
    };
    if ids.iter().all(|&id| name(id) == name(ids[0])) {
        return format!("{} ({})", name(ids[0]), ids.len());
    }
    format!("{} RGB-Zubehörteile", ids.len())
}

struct Toolbar {
    layout: Layout,
    lighting_layout: Layout,
    system_layout: Layout,
    system_sections: system::Sections,
    mouse_layout: Layout,
    fan_controls: Layout,
    fan_editor: FanEditor,
    sidebar: Layout,
    lighting: HWND,
    fans: HWND,
    system: HWND,
    mouse: HWND,
    mouse_status: HWND,
    mouse_values: [HWND; 4],
    mouse_controls: mouse::Controls,
    system_toggle: HWND,
    battery_toggle: HWND,
    fan_agent_toggle: HWND,
    fan_agent_status: HWND,
    fan_sensor_status: HWND,
    fan_gpu_status: HWND,
    fan_sensor_install: HWND,
    fan_agent_autostart: HWND,
    fan_empty: HWND,
    title: HWND,
    profile: HWND,
    active_profile: HWND,
    profile_state: HWND,
    startup_lighting_toggle: HWND,
    windows_lighting_toggle: HWND,
    rgb_scope: HWND,
    rgb_devices: HWND,
    load: HWND,
    save: HWND,
    status: HWND,
    scan: HWND,
    controller_status: HWND,
    mouse_connection: HWND,
    color: HWND,
    off: HWND,
    empty_title: HWND,
    empty_hint: HWND,
}

impl Toolbar {
    fn create(parent: HWND, theme: &Theme) -> io::Result<Self> {
        let mut layout = Layout::new(parent, false);
        let mut lighting_layout = Layout::new(parent, false);
        let mut system_layout = Layout::new(parent, true);
        let mut mouse_layout = Layout::new(parent, true);
        let mut fan_controls = Layout::new(parent, true);
        let mut sidebar = Layout::new(parent, true);
        let brand = sidebar.label("NZXT CTRL", [38, 42, 116, 22], theme.small)?;
        let lighting = sidebar.button("Beleuchtung", [36, 82, 124, 38], theme.normal, true)?;
        let fans = sidebar.button("Lüfter", [36, 128, 124, 38], theme.normal, false)?;
        let system = sidebar.button("Systeminfo", [36, 174, 124, 38], theme.normal, false)?;
        let mouse = sidebar.button("Maus", [36, 220, 124, 38], theme.normal, false)?;
        let mouse_name = mouse_layout.label(
            "NZXT Lift Elite Wireless",
            [44, 113, 500, 28],
            theme.heading,
        )?;
        let mouse_status = mouse_layout.label("", [44, 145, 500, 22], theme.small)?;
        native::mark_panel(mouse_name);
        native::mark_panel(mouse_status);
        let mut mouse_values = [null_mut(); 4];
        for (index, (label, left, width)) in [
            ("Akkustand", 44, 150),
            ("Spannung", 214, 150),
            ("Ladestatus", 384, 150),
            ("Restlaufzeit", 554, 326),
        ]
        .into_iter()
        .enumerate()
        {
            let caption = mouse_layout.label(label, [left, 188, width, 22], theme.small)?;
            let value = mouse_layout.label("—", [left, 212, width, 32], theme.heading)?;
            if index == 0 {
                native::mark_accent(value);
            }
            native::mark_panel(caption);
            native::mark_panel(value);
            mouse_values[index] = value;
        }
        let mouse_controls = mouse::Controls::create(&mut mouse_layout, theme)?;
        system_layout.label(
            "CPU, GPU und RAM in der Taskleiste",
            [44, system::TRAY_PANEL[1] + 16, 600, 22],
            theme.normal,
        )?;
        let battery_caption = mouse_layout.label(
            "Akku in der Taskleiste anzeigen",
            [44, 284, 245, 24],
            theme.normal,
        )?;
        native::mark_panel(battery_caption);
        let system_toggle = system_layout.button(
            "Aus",
            [780, system::TRAY_PANEL[1] + 10, 100, 34],
            theme.normal,
            false,
        )?;
        let battery_toggle =
            mouse_layout.button("Aus", [304, 276, 100, 34], theme.normal, false)?;
        native::update_power(system_toggle, false);
        native::update_power(battery_toggle, false);
        native::mark_accent(brand);
        let title = layout.label("Beleuchtung", [24, 20, 420, 48], theme.title)?;
        fan_controls.label("Lüfter-Agent", [44, 108, 244, 27], theme.heading)?;
        let fan_agent_status = fan_controls.label("", [44, 140, 210, 22], theme.small)?;
        let fan_agent_autostart = fan_controls.label("", [264, 140, 330, 22], theme.small)?;
        fan_controls.label("CPU-Sensor", [44, 172, 190, 22], theme.normal)?;
        let fan_sensor_status = fan_controls.label("", [44, 194, 350, 22], theme.small)?;
        fan_controls.label("GPU-Sensor", [410, 172, 220, 22], theme.normal)?;
        let fan_gpu_status = fan_controls.label("", [410, 194, 220, 22], theme.small)?;
        let fan_sensor_install =
            fan_controls.button("", [652, 176, 228, 34], theme.normal, false)?;
        fan_controls.label("Hintergrundbetrieb", [618, 125, 152, 22], theme.normal)?;
        let fan_agent_toggle =
            fan_controls.button("Aus", [780, 118, 100, 34], theme.normal, false)?;
        native::update_power(fan_agent_toggle, false);
        let fan_empty = layout.label(
            "Kein unterstützter Lüftercontroller verfügbar.",
            [116, FAN_TOP + 30, 740, 32],
            theme.heading,
        )?;
        native::mark_panel(fan_empty);
        let scan = layout.button("Neu suchen", [768, 25, 132, 36], theme.normal, false)?;
        let controller_status = layout.label(
            "Controllerstatus unbekannt",
            [482, 24, 270, 20],
            theme.normal,
        )?;
        let mouse_connection =
            layout.label("Maus noch nicht geprüft", [482, 45, 270, 20], theme.small)?;
        let label = lighting_layout.label("Beleuchtungsprofil", [44, 109, 360, 20], theme.small)?;
        let profile = lighting_layout.profile_box([44, 139, 255, 230], theme.normal)?;
        let load = lighting_layout.button("Laden", [309, 134, 83, 34], theme.normal, false)?;
        let save = lighting_layout.button("Speichern", [400, 134, 114, 34], theme.normal, false)?;
        let active_profile = lighting_layout.label("", [44, 180, 277, 22], theme.small)?;
        let profile_state = lighting_layout.label("", [332, 180, 182, 22], theme.small)?;
        let startup_lighting_label = lighting_layout.label(
            "Profil beim App-Start anwenden",
            [44, 220, 350, 22],
            theme.normal,
        )?;
        let startup_lighting_toggle =
            lighting_layout.button("An", [414, 213, 100, 34], theme.normal, false)?;
        let windows_lighting_label = lighting_layout.label(
            "Profil bei Windows-Anmeldung anwenden",
            [44, 262, 350, 22],
            theme.normal,
        )?;
        let windows_lighting_toggle =
            lighting_layout.button("Aus", [414, 255, 100, 34], theme.normal, false)?;
        let channels =
            lighting_layout.label("Alle Controller", [568, 109, 304, 20], theme.small)?;
        let color =
            lighting_layout.button("Farbe wählen", [568, 134, 182, 34], theme.normal, false)?;
        let off = lighting_layout.button("Alle aus", [760, 134, 120, 34], theme.normal, false)?;
        let rgb_scope = lighting_layout.label("", [568, 180, 312, 22], theme.small)?;
        let empty_title = lighting_layout.label(
            "Keine Controller verfügbar",
            [116, DEVICES_TOP + 23, 720, 27],
            theme.heading,
        )?;
        let empty_hint = lighting_layout.label(
            "Prüfe die USB-Verbindung und klicke auf „Neu suchen“.",
            [116, DEVICES_TOP + 52, 740, 23],
            theme.normal,
        )?;
        for control in [
            label,
            active_profile,
            profile_state,
            startup_lighting_label,
            startup_lighting_toggle,
            windows_lighting_label,
            windows_lighting_toggle,
            rgb_scope,
            load,
            save,
            channels,
            color,
            off,
            empty_title,
            empty_hint,
        ] {
            native::mark_panel(control);
        }
        let rgb_devices =
            lighting_layout.label("Controller", [24, DEVICES_TOP - 44, 376, 32], theme.heading)?;
        let status = layout.label("", [24, 71, 876, 23], theme.small)?;
        Ok(Self {
            layout,
            lighting_layout,
            system_layout,
            system_sections: system::Sections::create(parent, theme)?,
            mouse_layout,
            fan_controls,
            fan_editor: FanEditor::create(parent, theme)?,
            sidebar,
            lighting,
            fans,
            system,
            mouse,
            mouse_status,
            mouse_values,
            mouse_controls,
            system_toggle,
            battery_toggle,
            fan_agent_toggle,
            fan_agent_status,
            fan_sensor_status,
            fan_gpu_status,
            fan_sensor_install,
            fan_agent_autostart,
            fan_empty,
            title,
            profile,
            active_profile,
            profile_state,
            startup_lighting_toggle,
            windows_lighting_toggle,
            rgb_scope,
            rgb_devices,
            load,
            save,
            status,
            scan,
            controller_status,
            mouse_connection,
            color,
            off,
            empty_title,
            empty_hint,
        })
    }

    fn show_devices(&self, count: usize, ports: usize, lighting: bool) {
        let controllers = match count {
            0 => "Keine NZXT-Controller gefunden".into(),
            1 => "1 NZXT-Controller verbunden".into(),
            _ => format!("{count} NZXT-Controller verbunden"),
        };
        if get_text(self.controller_status) != controllers {
            set_text(self.controller_status, &controllers);
        }
        set_text(self.rgb_devices, &format!("Controller ({count})"));
        let scope = match ports {
            0 => "Keine RGB-Kanäle verfügbar".to_owned(),
            _ => format!("{} verfügbar", rgb_channel_count(ports)),
        };
        set_text(self.rgb_scope, &scope);
        unsafe {
            EnableWindow(self.color, (ports > 0).into());
            EnableWindow(self.off, (ports > 0).into());
            let show = if lighting && count == 0 {
                SW_SHOWNA
            } else {
                SW_HIDE
            };
            ShowWindow(self.empty_title, show);
            ShowWindow(self.empty_hint, show);
        }
    }
}

#[derive(Clone, Copy)]
enum Scope {
    All,
    Group(usize),
    Channel(usize, u8),
}

impl Scope {
    fn includes(self, group: usize, channel: u8) -> bool {
        match self {
            Self::All => true,
            Self::Group(index) => index == group,
            Self::Channel(index, port) => index == group && port == channel,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Lighting,
    Fans,
    System,
    Mouse,
}

struct Window {
    toolbar: OnceCell<Toolbar>,
    groups: RefCell<Vec<Group>>,
    tab: Cell<Tab>,
    monitor: RefCell<Option<Monitor>>,
    readings: RefCell<Readings>,
    details: RefCell<Details>,
    system_icon: RefCell<Option<SystemIcon>>,
    sensor_setup: RefCell<Option<Child>>,
    battery_client: RefCell<battery_agent::Client>,
    battery: RefCell<Option<battery_tray::Battery>>,
    fan_poll: RefCell<Option<FanPoll>>,
    fan_overview: Cell<FanOverview>,
    next_fan_poll: Cell<Instant>,
    theme: Theme,
    profiles: RefCell<Profiles>,
    path: Option<PathBuf>,
    profile_error: Option<String>,
    draft: RefCell<ChannelSettings>,
    left: Cell<i32>,
    scroll: Cell<i32>,
    height: Cell<i32>,
}

impl Window {
    fn new() -> Self {
        let loaded =
            Profiles::path().and_then(|path| Profiles::load(&path).map(|data| (path, data)));
        let (path, profiles, profile_error) = match loaded {
            Ok((path, profiles)) => (Some(path), profiles, None),
            Err(error) => (
                None,
                Profiles::default(),
                Some(format!(
                    "Profilablage konnte nicht geöffnet werden. {error}"
                )),
            ),
        };
        let draft = profiles.active_lighting().cloned().unwrap_or_default();
        Self {
            toolbar: OnceCell::new(),
            groups: RefCell::new(Vec::new()),
            tab: Cell::new(Tab::Lighting),
            monitor: RefCell::new(None),
            readings: RefCell::new(Readings::default()),
            details: RefCell::new(Details::default()),
            system_icon: RefCell::new(None),
            sensor_setup: RefCell::new(None),
            battery_client: RefCell::new(battery_agent::Client::default()),
            battery: RefCell::new(None),
            fan_poll: RefCell::new(None),
            fan_overview: Cell::new(FanOverview::Absent),
            next_fan_poll: Cell::new(Instant::now()),
            theme: Theme::new(),
            profiles: RefCell::new(profiles),
            path,
            profile_error,
            draft: RefCell::new(draft),
            left: Cell::new(0),
            scroll: Cell::new(0),
            height: Cell::new(DEVICES_TOP + EMPTY_HEIGHT + 24),
        }
    }

    fn status(&self, message: &str) {
        if let Some(toolbar) = self.toolbar.get() {
            set_text(toolbar.status, message);
        }
    }

    fn refresh(&self, parent: HWND) -> io::Result<()> {
        let devices = controllers()?;
        let mut draft = self.draft.borrow_mut();
        let mut groups = self.groups.borrow_mut();
        let editor = self.toolbar.get().map(|toolbar| &toolbar.fan_editor);
        let mut pending_brightness = HashMap::new();
        for group in groups.iter() {
            for row in &group.rows {
                match row.setting() {
                    Ok(setting) => {
                        draft.insert(row.key.clone(), setting);
                    }
                    Err(_) => {
                        let setting = draft.entry(row.key.clone()).or_default();
                        setting.color = row.color.get();
                        setting.on = row.on.get();
                        pending_brightness.insert(row.key.clone(), get_text(row.brightness));
                    }
                }
            }
        }
        let selected_key = editor.and_then(|editor| {
            let selected = editor.selected.replace(null_mut());
            groups
                .iter()
                .flat_map(|group| &group.fans)
                .find(|fan| fan.select == selected)
                .map(|fan| fan.key.clone())
        });
        for group in groups.iter_mut() {
            for row in &group.rows {
                row.cancel_brightness(parent);
            }
            group.layout.clear();
            group.fan_layout.clear();
        }
        groups.clear();
        self.discard_fan_poll();
        let mut y = DEVICES_TOP;
        let mut fan_y = FAN_TOP;
        let profiles = self.profiles.borrow();
        for device in devices {
            let group = Group::create(parent, &self.theme, device, y, fan_y, &profiles, &draft)?;
            for row in &group.rows {
                if let Some(value) = pending_brightness.remove(&row.key) {
                    set_text(row.brightness, &value);
                }
            }
            y += group.height + 16;
            if group.fan_height > 0 {
                fan_y += group.fan_height + 16;
            }
            groups.push(group);
        }
        self.fan_overview
            .set(if groups.iter().any(|group| !group.fans.is_empty()) {
                FanOverview::Pending
            } else {
                FanOverview::Absent
            });
        if let Some(editor) = editor {
            let rows = groups
                .iter()
                .flat_map(|group| group.fans.iter().map(|fan| (group.fan_y, fan)));
            if let Some((top, fan)) = rows
                .clone()
                .find(|(_, fan)| Some(&fan.key) == selected_key.as_ref())
                .or_else(|| rows.clone().next())
            {
                editor.select(rows.map(|(_, fan)| fan), fan, top);
            }
        }
        drop(groups);
        drop(profiles);
        drop(draft);
        self.status("");
        self.update_view(parent, self.scroll.get());
        if self.tab.get() == Tab::Lighting
            && let Some(error) = &self.profile_error
        {
            self.status(error);
        }
        Ok(())
    }

    fn update_view(&self, parent: HWND, scroll: i32) {
        let tab = self.tab.get();
        let fans = tab == Tab::Fans;
        let lighting = tab == Tab::Lighting;
        let system = tab == Tab::System;
        let mouse = tab == Tab::Mouse;
        let groups = self.groups.borrow();
        for group in groups.iter() {
            group.layout.show(lighting);
            group.fan_layout.show(fans);
        }
        let last_fan = groups.iter().rfind(|group| group.fan_height > 0);
        if let Some(toolbar) = self.toolbar.get() {
            set_text(
                toolbar.title,
                match tab {
                    Tab::Lighting => "Beleuchtung",
                    Tab::Fans => "Lüfter",
                    Tab::System => "Systeminfo",
                    Tab::Mouse => "Maus",
                },
            );
            native::set_primary(toolbar.lighting, lighting);
            native::set_primary(toolbar.fans, fans);
            native::set_primary(toolbar.system, system);
            native::set_primary(toolbar.mouse, mouse);
            toolbar.lighting_layout.show(lighting);
            toolbar.system_layout.show(system);
            toolbar.system_sections.show(system);
            toolbar.mouse_layout.show(mouse);
            toolbar.fan_controls.show(fans);
            toolbar.fan_editor.show(fans && last_fan.is_some());
            toolbar.show_devices(
                groups.len(),
                groups.iter().map(|g| g.rows.len()).sum(),
                lighting,
            );
            if lighting {
                self.refresh_lighting_profile(toolbar);
            }
            unsafe {
                ShowWindow(
                    toolbar.fan_empty,
                    if fans && last_fan.is_none() {
                        SW_SHOWNA
                    } else {
                        SW_HIDE
                    },
                );
            }
        }
        let bottom = if system {
            self.toolbar.get().map_or(0, |toolbar| {
                toolbar.system_sections.bottom(&self.details.borrow())
            })
        } else if mouse {
            mouse::BOTTOM
        } else if fans {
            last_fan.map_or(FAN_TOP + EMPTY_HEIGHT, |g| {
                let editor_bottom = self.toolbar.get().map_or(0, |toolbar| {
                    let [_, y, _, height] = toolbar.fan_editor.panel();
                    y + height
                });
                (g.fan_y + g.fan_height).max(editor_bottom)
            })
        } else {
            groups
                .last()
                .map_or(DEVICES_TOP + EMPTY_HEIGHT, |g| g.y + g.height)
        };
        self.height.set(bottom + 24);
        drop(groups);
        self.position(parent, scroll);
        if let Err(error) = self.sync_monitor(parent) {
            self.status(&error.to_string());
        }
        self.sync_fans(parent);
    }

    fn sync_fans(&self, parent: HWND) {
        if self.tab.get() == Tab::Fans {
            self.update_fan_agent_controls();
            self.update_fan_autostart_status();
        }
        if matches!(self.tab.get(), Tab::Fans | Tab::System) {
            if unsafe { SetTimer(parent, FAN_TIMER_ID, FAN_TIMER_TICK_MS, None) } == 0 {
                self.status("Lüftermessung konnte nicht gestartet werden.");
            } else {
                self.next_fan_poll.set(Instant::now());
                self.poll_fans(parent);
            }
        } else {
            unsafe { KillTimer(parent, FAN_TIMER_ID) };
        }
    }

    fn update_fan_agent_controls(&self) {
        let Some(toolbar) = self.toolbar.get() else {
            return;
        };
        let enabled = self.profiles.borrow().fan_agent_enabled();
        let running = crate::fan_agent::is_running();
        let text = match (enabled, running) {
            (true, true) => {
                let details = self.details.borrow();
                if details.hardware_sampled.is_none() {
                    "Status · Sensorprüfung …"
                } else if details.hardware.cpu_temperature.is_none() {
                    "Status · Eingeschränkt"
                } else {
                    "Status · Läuft"
                }
            }
            (false, true) => "Status · Wird beendet …",
            (_, false) => "Status · Läuft nicht",
        };
        if get_text(toolbar.fan_agent_status) != text {
            set_text(toolbar.fan_agent_status, text);
        }
        let caption = if enabled { "An" } else { "Aus" };
        if get_text(toolbar.fan_agent_toggle) != caption {
            native::update_power(toolbar.fan_agent_toggle, enabled);
        }
        unsafe { EnableWindow(toolbar.fan_agent_toggle, (enabled || !running).into()) };
    }

    fn update_fan_autostart_status(&self) {
        if let Some(toolbar) = self.toolbar.get() {
            let status = match crate::fan_agent::has_startup_entry() {
                Ok(true) => "Windows-Autostart · Eintrag vorhanden",
                Ok(false) => "Windows-Autostart · Aus",
                Err(_) => "Windows-Autostart · Unbekannt",
            };
            set_text(toolbar.fan_agent_autostart, status);
        }
    }

    fn sync_monitor(&self, parent: HWND) -> io::Result<()> {
        let mut monitor = self.monitor.borrow_mut();
        if self.system_icon.borrow().is_none() && !matches!(self.tab.get(), Tab::System | Tab::Fans)
        {
            if monitor.take().is_some() {
                self.details.borrow_mut().hardware_sampled = None;
            }
        } else if monitor.is_none() {
            *monitor = Some(Monitor::start(parent)?);
        }
        drop(monitor);
        self.update_system_info(parent);
        Ok(())
    }

    fn update_system_info(&self, parent: HWND) {
        if let Some(monitor) = self.monitor.borrow().as_ref()
            && let Ok(sample) = monitor.readings.try_recv()
        {
            if let Some(icon) = self.system_icon.borrow_mut().as_mut() {
                icon.update(&sample.readings);
            }
            *self.readings.borrow_mut() = sample.readings;
            *self.details.borrow_mut() = sample.details;
        }
        if self.tab.get() == Tab::Fans {
            self.refresh_fan_editor(parent);
            self.update_sensor_install(parent);
        }
        if self.tab.get() == Tab::System {
            self.refresh_system_view(parent);
        }
    }

    fn refresh_system_view(&self, parent: HWND) {
        let Some(toolbar) = self.toolbar.get() else {
            return;
        };
        let height = toolbar.system_sections.bottom(&self.details.borrow()) + 24;
        if self.height.replace(height) != height {
            self.position(parent, self.scroll.get());
        } else {
            toolbar.system_sections.position(
                &self.details.borrow(),
                self.left.get(),
                self.scroll.get(),
            );
            self.invalidate_system_area(parent, height);
        }
        self.update_sensor_install(parent);
    }

    fn invalidate_system_area(&self, parent: HWND, bottom: i32) {
        let area = RECT {
            left: self.left.get() + 24,
            top: system::CARDS_TOP - self.scroll.get(),
            right: self.left.get() + WIDTH,
            bottom: bottom - self.scroll.get(),
        };
        unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(parent, &area, 0) };
    }

    fn invalidate_system_overview(&self, parent: HWND) {
        if self.tab.get() == Tab::System {
            self.invalidate_system_area(parent, system::OVERVIEW_BOTTOM);
        }
    }

    fn update_sensor_install(&self, parent: HWND) {
        let Some(toolbar) = self.toolbar.get() else {
            return;
        };
        let mut setup = self.sensor_setup.borrow_mut();
        let result = match setup.as_mut().map(Child::try_wait) {
            Some(Ok(Some(status))) => Some(status.success()),
            Some(Err(_)) => Some(false),
            _ => None,
        };
        if result.is_some() {
            setup.take();
        }
        let installing = setup.is_some();
        drop(setup);
        let fans = self.tab.get() == Tab::Fans;
        let details = self.details.borrow();
        let (install, label, visible) = if fans {
            let status = system::fan_sensor_status(&details, installing);
            if get_text(toolbar.fan_sensor_status) != status {
                set_text(toolbar.fan_sensor_status, &status);
            }
            let gpu = system::fan_gpu_status(&details);
            if get_text(toolbar.fan_gpu_status) != gpu {
                set_text(toolbar.fan_gpu_status, &gpu);
            }
            let label = if installing {
                Some("Installation läuft …")
            } else {
                system::sensor_setup_label(&details)
            };
            (toolbar.fan_sensor_install, label, label.is_some())
        } else {
            let sections = &toolbar.system_sections;
            let visible = sections.setup_expanded();
            let pawnio_label = if installing {
                "Installation läuft …"
            } else if crate::sensor_service::pawnio_missing() {
                "PawnIO installieren"
            } else {
                "PawnIO neu installieren"
            };
            let agent_preference = self.profiles.borrow().fan_agent_enabled;
            let agent_label = if agent_preference != Some(false)
                && (crate::fan_agent::has_startup_entry().unwrap_or(false)
                    || crate::fan_agent::is_running()
                    || agent_preference == Some(true))
            {
                "Lüfter-Agent neu installieren"
            } else {
                "Lüfter-Agent installieren"
            };
            if get_text(sections.fan_agent) != agent_label {
                set_text(sections.fan_agent, agent_label);
            }
            unsafe {
                EnableWindow(sections.fan_agent, (!installing).into());
                ShowWindow(
                    sections.fan_agent,
                    if visible { SW_SHOWNA } else { SW_HIDE },
                );
            }
            (sections.pawnio, Some(pawnio_label), visible)
        };
        drop(details);
        if let Some(text) = label
            && get_text(install) != text
        {
            set_text(install, text);
        }
        unsafe {
            EnableWindow(install, (!installing).into());
            ShowWindow(install, if visible { SW_SHOWNA } else { SW_HIDE });
        }
        if result == Some(false) {
            let message = "Das Sensor-Setup wurde abgebrochen oder ist fehlgeschlagen.";
            unsafe {
                MessageBoxW(
                    parent,
                    wide(message).as_ptr(),
                    w!("CPU-Sensoren"),
                    MB_OK | MB_ICONWARNING,
                );
            }
        } else if result == Some(true) {
            self.status("Sensor-Setup abgeschlossen.");
        }
    }

    fn search_mouse(&self) -> io::Result<()> {
        let mut client = self.battery_client.borrow_mut();
        client.connect()?;
        if client.view.is_some() {
            client.refresh()?;
        }
        drop(client);
        if self.battery.borrow().is_none() {
            self.set_mouse_connection("Suche nach Maus …");
            self.update_mouse("Suche nach Maus …");
        }
        Ok(())
    }

    fn set_mouse_connection(&self, status: &str) {
        if let Some(toolbar) = self.toolbar.get()
            && get_text(toolbar.mouse_connection) != status
        {
            set_text(toolbar.mouse_connection, status);
        }
    }

    fn update_battery(&self, parent: HWND) {
        let client = self.battery_client.borrow();
        let active = client.view.as_ref();
        *self.battery.borrow_mut() = active
            .filter(|monitor| monitor.connected)
            .and_then(|monitor| monitor.battery());
        let connection = match active {
            Some(monitor) if monitor.connected => "Maus verbunden",
            Some(monitor) if !monitor.polled => "Suche nach Maus …",
            Some(_) => "Keine unterstützte Maus gefunden",
            None => "Suche nach Maus …",
        };
        if let Some(toolbar) = self.toolbar.get() {
            native::update_power(
                toolbar.battery_toggle,
                active.is_some_and(|monitor| monitor.tray_visible),
            );
            toolbar.mouse_controls.update(active);
        }
        drop(client);
        self.set_mouse_connection(connection);
        self.update_mouse("Keine Mausdaten verfügbar");
        self.invalidate_system_overview(parent);
        if self.tab.get() == Tab::Mouse {
            let bounds = RECT {
                left: self.left.get() + MOUSE_PANEL[0],
                top: MOUSE_PANEL[1] + MOUSE_PANEL[3] - self.scroll.get(),
                right: self.left.get() + WIDTH,
                bottom: mouse::BOTTOM - self.scroll.get(),
            };
            unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(parent, &bounds, 0) };
        }
    }

    fn open_mouse(&self, parent: HWND) {
        if let Some(toolbar) = self.toolbar.get() {
            if self.tab.get() != Tab::Mouse
                && let Err(error) = self.command(parent, toolbar.mouse, BN_CLICKED as usize)
            {
                self.status(&error.to_string());
            }
            unsafe {
                if IsIconic(parent) != 0 {
                    ShowWindow(parent, SW_RESTORE);
                }
                SetForegroundWindow(parent);
            }
        }
    }

    fn update_mouse(&self, unavailable: &str) {
        let Some(toolbar) = self.toolbar.get() else {
            return;
        };
        let battery = self.battery.borrow();
        let (status, values) = match battery.as_ref() {
            Some(battery) => {
                let runtime = if battery.charging {
                    "—".into()
                } else {
                    battery.remaining_runtime.map_or_else(
                        || "Zu wenig Messwerte".into(),
                        crate::tray::runtime_label,
                    )
                };
                (
                    battery.connection.as_str(),
                    [
                        format!("{} %", battery.percent),
                        format!("{} mV", battery.voltage_mv),
                        if battery.charging { "Lädt" } else { "Akkubetrieb" }.into(),
                        runtime,
                    ],
                )
            }
            None => {
                let last = self
                    .battery_client
                    .borrow()
                    .view
                    .as_ref()
                    .and_then(|monitor| monitor.battery());
                if let Some(last) = last {
                    (
                        "Nicht verbunden · letzter Messwert",
                        [
                            format!("{} %", last.percent),
                            format!("{} mV", last.voltage_mv),
                            "—".into(),
                            "—".into(),
                        ],
                    )
                } else {
                    (unavailable, std::array::from_fn(|_| "—".into()))
                }
            }
        };
        if get_text(toolbar.mouse_status) != status {
            set_text(toolbar.mouse_status, status);
        }
        for (control, value) in toolbar.mouse_values.into_iter().zip(values) {
            if get_text(control) != value {
                set_text(control, &value);
            }
        }
    }
    fn update_profile_list(&self, toolbar: &Toolbar, text: &str) {
        unsafe {
            SendMessageW(toolbar.profile, CB_RESETCONTENT, 0, 0);
            for name in self.profiles.borrow().saved.keys() {
                SendMessageW(
                    toolbar.profile,
                    CB_ADDSTRING,
                    0,
                    wide(name).as_ptr() as isize,
                );
            }
        }
        set_text(toolbar.profile, text);
    }

    fn lighting_settings(&self) -> io::Result<ChannelSettings> {
        let mut settings = self.draft.borrow().clone();
        for row in self.groups.borrow().iter().flat_map(|group| &group.rows) {
            settings.insert(row.key.clone(), row.setting()?);
        }
        Ok(settings)
    }

    fn refresh_lighting_profile(&self, toolbar: &Toolbar) {
        let profiles = self.profiles.borrow();
        let active = profiles
            .active
            .as_ref()
            .and_then(|name| profiles.saved.get(name).map(|settings| (name, settings)));
        let (caption, state) = if let Some((name, saved)) = active {
            let state = match self.lighting_settings() {
                Ok(settings) if matches_lighting_profile(&settings, saved) => "Gespeichert",
                Ok(_) => "Ungespeicherte Änderungen",
                Err(_) => "Helligkeit prüfen",
            };
            (format!("Aktiv · {name}"), state)
        } else {
            ("Kein Profil aktiv".into(), "")
        };
        if get_text(toolbar.active_profile) != caption {
            set_text(toolbar.active_profile, &caption);
        }
        if get_text(toolbar.profile_state) != state {
            set_text(toolbar.profile_state, state);
        }
    }

    fn update_store(&self, update: impl FnOnce(&mut Profiles)) -> io::Result<()> {
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| io::Error::other("Profilablage ist nicht verfügbar."))?;
        *self.profiles.borrow_mut() = Profiles::update(path, update)?;
        Ok(())
    }

    fn name_changed(&self, control: HWND, key: &str, confirmation: &str) -> io::Result<()> {
        let value = get_text(control);
        let name = value.trim();
        let unchanged = self
            .profiles
            .borrow()
            .names
            .get(key)
            .map(String::as_str)
            .unwrap_or("")
            == name;
        if !unchanged {
            self.update_store(|data| data.remember_name(key, name))?;
            self.status(confirmation);
        }
        if value != name {
            set_text(control, name);
        }
        Ok(())
    }

    fn save_profile(&self, parent: HWND, toolbar: &Toolbar) -> io::Result<()> {
        let name = get_text(toolbar.profile).trim().to_owned();
        if name.is_empty() {
            return Err(io::Error::other(
                "Gib einen Namen für das Beleuchtungsprofil ein.",
            ));
        }
        let settings = self.lighting_settings()?;
        let names: Vec<_> = self
            .groups
            .borrow()
            .iter()
            .flat_map(|group| &group.rows)
            .map(|row| (row.key.clone(), get_text(row.name)))
            .collect();
        let existing = self.profiles.borrow().saved.get(&name).cloned();
        if existing
            .as_ref()
            .is_some_and(|existing| existing != &settings)
            && !confirm(
                parent,
                &format!("Gespeicherte Einstellungen für „{name}“ ersetzen?"),
            )
        {
            return Ok(());
        }
        self.update_store(|profiles| {
            profiles.active = Some(name.clone());
            profiles.saved.insert(name.clone(), settings.clone());
            for (key, alias) in names {
                profiles.remember_name(&key, &alias);
            }
        })?;
        *self.draft.borrow_mut() = settings;
        self.update_profile_list(toolbar, &name);
        self.refresh_lighting_profile(toolbar);
        self.status(&format!("Profil „{name}“ gespeichert."));
        Ok(())
    }

    fn load_profile(&self, parent: HWND, toolbar: &Toolbar) -> io::Result<()> {
        let name = get_text(toolbar.profile).trim().to_owned();
        let settings = self
            .profiles
            .borrow()
            .saved
            .get(&name)
            .cloned()
            .ok_or_else(|| io::Error::other("Wähle ein gespeichertes Beleuchtungsprofil aus."))?;
        self.update_store(|profiles| profiles.active = Some(name.clone()))?;
        // Updating the edit controls emits EN_CHANGE. The single profile write
        // below covers all channels once the controls have been populated.
        for row in self
            .groups
            .borrow_mut()
            .iter()
            .flat_map(|group| &group.rows)
        {
            row.cancel_brightness(parent);
            row.show(settings.get(&row.key).copied().unwrap_or_default());
        }
        *self.draft.borrow_mut() = settings;
        self.apply(parent, Scope::All, false)
            .map_err(|error| io::Error::other(format!("Profil „{name}“ geladen. {error}")))?;
        self.status(&format!("Profil „{name}“ geladen und übertragen."));
        Ok(())
    }

    fn pick_color(&self, parent: HWND, scope: Scope) -> io::Result<()> {
        let groups = self.groups.borrow();
        let mut rows = groups.iter().enumerate().flat_map(|(index, group)| {
            group
                .rows
                .iter()
                .filter(move |row| scope.includes(index, row.channel))
        });
        let Some(first) = rows.next() else {
            return Err(io::Error::other(
                "Für diese Auswahl sind keine RGB-Kanäle verfügbar.",
            ));
        };
        let count = 1 + rows.clone().count();
        let (target, detail) = match scope {
            Scope::All => ("Alle Controller".into(), rgb_channel_count(count)),
            Scope::Group(index) => (groups[index].device.name.into(), rgb_channel_count(count)),
            Scope::Channel(index, channel) => {
                let alias = get_text(first.name);
                let name = if alias.trim().is_empty() {
                    format!("RGB {channel:02}")
                } else {
                    format!("RGB {channel:02} · {}", alias.trim())
                };
                (name, groups[index].device.name.into())
            }
        };
        if let Some(color) = picker::pick(parent, &self.theme, first.color.get(), &target, &detail)?
        {
            for row in std::iter::once(first).chain(rows) {
                row.set_color(color);
                row.set_power(true);
            }
            self.apply(parent, scope, false)?;
        }
        Ok(())
    }

    fn apply(&self, parent: HWND, scope: Scope, off: bool) -> io::Result<()> {
        let result = self.write_lighting(parent, scope, off);
        if let Some(toolbar) = self.toolbar.get() {
            self.refresh_lighting_profile(toolbar);
        }
        result
    }

    fn apply_startup_lighting(&self, parent: HWND) -> io::Result<()> {
        let profiles = self.profiles.borrow();
        let active = profiles
            .active
            .as_ref()
            .filter(|name| profiles.saved.contains_key(*name));
        if profiles.apply_lighting_on_startup()
            && let Some(name) = active
            && self
                .groups
                .borrow()
                .iter()
                .any(|group| !group.rows.is_empty())
        {
            self.apply(parent, Scope::All, false).map_err(|error| {
                io::Error::other(format!("Profil „{name}“ beim Start: {error}"))
            })?;
        }
        Ok(())
    }

    fn write_lighting(&self, parent: HWND, scope: Scope, off: bool) -> io::Result<()> {
        let groups = self.groups.borrow();
        let mut writes = Vec::new();
        for (index, group) in groups.iter().enumerate() {
            let mut channels = Vec::new();
            for row in &group.rows {
                if !scope.includes(index, row.channel) {
                    continue;
                }
                let color = if off {
                    row.set_power(false);
                    Color::BLACK
                } else {
                    row.setting()?.output()
                };
                row.cancel_brightness(parent);
                channels.push((row.channel, color));
            }
            if !channels.is_empty() {
                writes.push((&group.device, channels));
            }
        }
        if writes.is_empty() {
            return Err(io::Error::other(
                "Für diese Auswahl sind keine RGB-Kanäle verfügbar.",
            ));
        }
        let mut success = 0;
        let mut failures = Vec::new();
        for (device, channels) in writes {
            match device.set_colors(&channels) {
                Ok(()) => success += channels.len(),
                Err(error) => failures.push((device.name, error)),
            }
        }
        if failures.is_empty() {
            self.status(&format!("{success} RGB-Kanäle aktualisiert."));
            return Ok(());
        }
        let (device, error) = &failures[0];
        let detail = if error.raw_os_error() == Some(32) {
            "USB-Zugriff belegt. Beende NZXT CAM vollständig und versuche es erneut.".to_owned()
        } else {
            error.to_string()
        };
        Err(io::Error::other(format!(
            "{success} Kanäle aktualisiert. {device} – {detail}"
        )))
    }

    fn commit_brightness(
        &self,
        parent: HWND,
        source: HWND,
        wait_for_deadline: bool,
    ) -> io::Result<()> {
        let groups = self.groups.borrow();
        for (index, group) in groups.iter().enumerate() {
            if let Some(row) = group.rows.iter().find(|row| row.brightness == source) {
                if row
                    .brightness_due
                    .get()
                    .is_some_and(|due| !wait_for_deadline || Instant::now() >= due)
                {
                    row.cancel_brightness(parent);
                    return self.apply(parent, Scope::Channel(index, row.channel), false);
                }
                break;
            }
        }
        Ok(())
    }

    fn command(&self, parent: HWND, source: HWND, notification: usize) -> io::Result<()> {
        let Some(toolbar) = self.toolbar.get() else {
            return Ok(());
        };
        // The profile combo box emits notifications as its selection and text change.
        if source == toolbar.profile || source == toolbar.fan_editor.mode {
            if matches!(
                notification as u32,
                CBN_SETFOCUS | CBN_KILLFOCUS | CBN_DROPDOWN | CBN_CLOSEUP | CBN_SELCHANGE
            ) {
                unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(source, null(), 0) };
            }
            if source == toolbar.profile {
                return Ok(());
            }
        }
        let editor = &toolbar.fan_editor;
        if notification == EN_CHANGE as usize && editor.edits_curve(source) {
            self.invalidate_fan_editor(parent);
            return Ok(());
        }
        if source == editor.mode && notification == CBN_SELCHANGE as usize {
            self.update_view(parent, self.scroll.get());
            return Ok(());
        }
        if notification == BN_CLICKED as usize {
            if self.tab.get() == Tab::System && toolbar.system_sections.toggle(source) {
                self.refresh_system_view(parent);
                return Ok(());
            }
            let pawnio = source == toolbar.system_sections.pawnio;
            if pawnio || source == toolbar.fan_sensor_install {
                if self.sensor_setup.borrow().is_none()
                    && (pawnio || system::sensor_setup_label(&self.details.borrow()).is_some())
                {
                    let setup = if pawnio {
                        system::setup_pawnio()
                    } else {
                        system::install_cpu_sensors()
                    };
                    match setup {
                        Ok(setup) => {
                            *self.sensor_setup.borrow_mut() = Some(setup);
                            self.update_sensor_install(parent);
                        }
                        Err(error) => {
                            let message = format!(
                                "Das CPU-Sensor-Setup konnte nicht gestartet werden. {error}"
                            );
                            unsafe {
                                MessageBoxW(
                                    parent,
                                    wide(&message).as_ptr(),
                                    w!("CPU-Sensoren"),
                                    MB_OK | MB_ICONWARNING,
                                )
                            };
                        }
                    }
                }
                return Ok(());
            }
            let install_agent = source == toolbar.system_sections.fan_agent;
            if install_agent || source == toolbar.fan_agent_toggle {
                if install_agent && self.sensor_setup.borrow().is_some() {
                    return Ok(());
                }
                let enabled = install_agent || !self.profiles.borrow().fan_agent_enabled();
                let path = self
                    .path
                    .as_deref()
                    .ok_or_else(|| io::Error::other("Profilablage ist nicht verfügbar."))?;
                let stopped = if install_agent {
                    crate::fan_agent::stop_for_reinstall(path)?
                } else {
                    true
                };
                let (profiles, startup) = Profiles::configure_fan_agent(path, Some(enabled))?;
                *self.profiles.borrow_mut() = profiles;
                let result = if enabled {
                    crate::fan_agent::ensure_running()
                } else {
                    crate::fan_agent::notify_settings_changed();
                    Ok(())
                };
                self.update_fan_agent_controls();
                self.update_fan_autostart_status();
                if install_agent {
                    let agent = result.and(startup).and_then(|()| {
                        if stopped {
                            return Ok(());
                        }
                        Err(io::Error::other(
                            "Autostart aktualisiert. Der laufende Lüfter-Agent konnte nicht rechtzeitig beendet werden.",
                        ))
                    });
                    let sensors = if crate::sensor_service::supports_cpu_temperature() {
                        system::install_cpu_sensors()
                            .map(|setup| {
                                *self.sensor_setup.borrow_mut() = Some(setup);
                                self.status("NZXT-Sensordienst wird eingerichtet …");
                            })
                            .map_err(|error| {
                                io::Error::other(format!(
                                    "Das Setup für den NZXT-Sensordienst konnte nicht starten. {error}"
                                ))
                            })
                    } else {
                        self.status("Lüfter-Agent eingerichtet. Die CPU wird vom Sensordienst nicht unterstützt.");
                        Ok(())
                    };
                    self.update_sensor_install(parent);
                    return agent.and(sensors);
                }
                return result.and(startup);
            }
            if source == toolbar.mouse_controls.refresh {
                return self.search_mouse();
            }
            if source == toolbar.mouse_controls.save {
                let result = toolbar
                    .mouse_controls
                    .read_settings()
                    .and_then(|settings| self.battery_client.borrow().save_settings(settings));
                toolbar.mouse_controls.set_settings_status(
                    &result
                        .map_or_else(|error| error.to_string(), |()| "Wird gespeichert …".into()),
                );
                return Ok(());
            }
            if source == toolbar.mouse_controls.background {
                let enabled = !battery_agent::enabled()?;
                battery_agent::set_enabled(enabled)?;
                native::update_power(source, enabled);
                return self.battery_client.borrow_mut().connect();
            }
            if source == toolbar.scan {
                let controllers = self.refresh(parent);
                let mouse = self.search_mouse();
                return controllers.and(mouse);
            }
            if source == toolbar.lighting
                || source == toolbar.fans
                || source == toolbar.system
                || source == toolbar.mouse
            {
                let tab = if source == toolbar.mouse {
                    Tab::Mouse
                } else if source == toolbar.system {
                    Tab::System
                } else if source == toolbar.fans {
                    Tab::Fans
                } else {
                    Tab::Lighting
                };
                if self.tab.replace(tab) != tab {
                    self.status("");
                    let scroll = if tab == Tab::Fans && !editor.selected.get().is_null() {
                        editor.panel()[1] - FAN_TOP
                    } else {
                        0
                    };
                    self.update_view(parent, scroll);
                }
                return Ok(());
            }
            if source == toolbar.system_toggle {
                let enabled = self.system_icon.borrow().is_none();
                if enabled {
                    *self.system_icon.borrow_mut() =
                        Some(SystemIcon::new(&self.readings.borrow())?);
                } else {
                    self.system_icon.borrow_mut().take();
                }
                native::update_power(toolbar.system_toggle, enabled);
                return self.sync_monitor(parent);
            }
            if source == toolbar.battery_toggle {
                return self.battery_client.borrow().toggle_tray();
            }
            if source == toolbar.save {
                return self.save_profile(parent, toolbar);
            }
            if source == toolbar.startup_lighting_toggle {
                let enabled = !self.profiles.borrow().apply_lighting_on_startup();
                self.update_store(|profiles| profiles.apply_lighting_on_startup = Some(enabled))?;
                native::update_power(source, enabled);
                self.status(if enabled {
                    "Profil wird beim App-Start angewendet."
                } else {
                    "Automatisches Anwenden beim App-Start deaktiviert."
                });
                return Ok(());
            }
            if source == toolbar.windows_lighting_toggle {
                let enabled = !lighting_startup::has_startup_entry()?;
                lighting_startup::set_startup(enabled)?;
                native::update_power(source, enabled);
                self.status(if enabled {
                    "Beleuchtungs-Autostart aktiviert."
                } else {
                    "Beleuchtungs-Autostart deaktiviert."
                });
                return Ok(());
            }
            if source == toolbar.load {
                return self.load_profile(parent, toolbar);
            }
            if source == toolbar.off {
                return self.apply(parent, Scope::All, true);
            }
            if source == toolbar.color {
                return self.pick_color(parent, Scope::All);
            }
        }
        let Ok(groups) = self.groups.try_borrow() else {
            return Ok(());
        };
        for (index, group) in groups.iter().enumerate() {
            if notification == EN_KILLFOCUS as usize {
                if let Some(fan) = group.fans.iter().find(|fan| source == fan.name) {
                    self.name_changed(fan.name, &fan.key, "Lüftername gespeichert.")?;
                    if editor.selected.get() == fan.select {
                        editor.show_title(fan);
                    }
                    return Ok(());
                }
            }
            if notification == BN_CLICKED as usize {
                if let Some(fan) = group.fans.iter().find(|fan| source == fan.select) {
                    editor.select(
                        groups.iter().flat_map(|group| &group.fans),
                        fan,
                        group.fan_y,
                    );
                    self.update_view(parent, self.scroll.get().min(group.fan_y - 16));
                    return Ok(());
                }
                if source == group.off {
                    return self.apply(parent, Scope::Group(index), true);
                }
                if source == group.color {
                    return self.pick_color(parent, Scope::Group(index));
                }
                if source == editor.apply
                    && let Some(fan) = group
                        .fans
                        .iter()
                        .find(|fan| fan.select == editor.selected.get())
                {
                    let settings = editor.edited_settings(fan)?;
                    self.update_store(|data| {
                        data.fans.insert(fan.key.clone(), settings);
                    })?;
                    fan.set_settings(settings);
                    if self.profiles.borrow().fan_agent_enabled() {
                        crate::fan_agent::ensure_running()?;
                    }
                    self.status(&format!(
                        "Lüfter {:02} · Steuerung gespeichert.",
                        fan.channel
                    ));
                    let monitor = self.sync_monitor(parent);
                    self.sync_fans(parent);
                    monitor?;
                    return Ok(());
                }
            }
            for row in &group.rows {
                if source == row.name && notification == EN_KILLFOCUS as usize {
                    return self.name_changed(row.name, &row.key, "Kanalname gespeichert.");
                }
                let scope = Scope::Channel(index, row.channel);
                if source == row.brightness {
                    if notification == EN_CHANGE as usize {
                        self.refresh_lighting_profile(toolbar);
                        let due =
                            Instant::now() + Duration::from_millis(u64::from(BRIGHTNESS_DELAY_MS));
                        row.brightness_due.set(Some(due));
                        if unsafe { SetTimer(parent, source as usize, BRIGHTNESS_DELAY_MS, None) }
                            == 0
                        {
                            return self.commit_brightness(parent, source, false);
                        }
                    } else if notification == EN_KILLFOCUS as usize {
                        return self.commit_brightness(parent, source, false);
                    }
                    return Ok(());
                }
                if notification == BN_CLICKED as usize {
                    if source == row.dim || source == row.brighten {
                        let current = row.setting()?.brightness;
                        let brightness = if source == row.dim {
                            current.saturating_sub(5)
                        } else {
                            (current + 5).min(100)
                        };
                        if brightness != current {
                            set_text(row.brightness, &brightness.to_string());
                            return self.commit_brightness(parent, row.brightness, false);
                        }
                        return Ok(());
                    }
                    if source == row.swatch {
                        return self.pick_color(parent, scope);
                    }
                    if source == row.power {
                        let turn_off = row.on.get();
                        if !turn_off {
                            row.set_power(true);
                        }
                        return self.apply(parent, scope, turn_off);
                    }
                }
            }
        }
        Ok(())
    }

    fn position(&self, window: HWND, offset: i32) {
        let mut bounds = RECT::default();
        unsafe { GetClientRect(window, &mut bounds) };
        let max = (self.height.get() - bounds.bottom).max(0);
        self.scroll.set(offset.clamp(0, max));
        let info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: self.height.get() - 1,
            nPage: bounds.bottom.max(0) as u32,
            nPos: self.scroll.get(),
            ..Default::default()
        };
        unsafe { SetScrollInfo(window, SB_VERT, &info, 1) };
        // Showing or hiding the scrollbar changes the available client width.
        unsafe { GetClientRect(window, &mut bounds) };
        let sidebar_left = ((bounds.right - SIDEBAR_WIDTH - WIDTH - 24) / 2).max(0);
        self.left.set(sidebar_left + SIDEBAR_WIDTH);
        if let Some(toolbar) = self.toolbar.get() {
            toolbar.sidebar.position(sidebar_left, 0);
            toolbar
                .fan_controls
                .position(self.left.get(), self.scroll.get());
            toolbar
                .fan_editor
                .position(self.left.get(), self.scroll.get());
            toolbar.layout.position(self.left.get(), self.scroll.get());
            toolbar
                .system_layout
                .position(self.left.get(), self.scroll.get());
            toolbar.system_sections.position(
                &self.details.borrow(),
                self.left.get(),
                self.scroll.get(),
            );
            toolbar
                .mouse_layout
                .position(self.left.get(), self.scroll.get());
            toolbar
                .lighting_layout
                .position(self.left.get(), self.scroll.get());
        }
        if let Ok(groups) = self.groups.try_borrow() {
            for group in groups.iter() {
                group.layout.position(self.left.get(), self.scroll.get());
                group
                    .fan_layout
                    .position(self.left.get(), self.scroll.get());
            }
        }
        unsafe {
            RedrawWindow(
                window,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
        }
    }

    fn paint(&self, window: HWND) {
        let mut paint = PAINTSTRUCT::default();
        let dc = unsafe { BeginPaint(window, &mut paint) };
        let x = self.left.get();
        let scroll = self.scroll.get();
        self.theme.draw_background(dc, &paint.rcPaint);
        native::draw_panel(dc, x - SIDEBAR_WIDTH + 24, 24, 148, 252);
        if self.tab.get() == Tab::Mouse {
            let [left, top, width, height] = MOUSE_PANEL;
            native::draw_panel(dc, x + left, top - scroll, width, height);
            let monitor = self.battery_client.try_borrow().ok();
            let history = monitor
                .as_deref()
                .and_then(|client| client.view.as_ref())
                .map(|monitor| &monitor.history);
            mouse::paint(dc, &self.theme, x, scroll, history);
            unsafe { EndPaint(window, &paint) };
            return;
        }
        if self.tab.get() == Tab::System {
            let detail = self.details.borrow();
            system::paint_overview(
                dc,
                &self.theme,
                x,
                scroll,
                &detail,
                self.fan_overview.get(),
                self.battery.borrow().as_ref(),
            );
            system::paint_load(dc, &self.theme, x, scroll, &self.readings.borrow(), &detail);
            let [left, top, width, height] = system::TRAY_PANEL;
            native::draw_panel(dc, x + left, top - scroll, width, height);
            if let Some(toolbar) = self.toolbar.get() {
                toolbar
                    .system_sections
                    .paint(dc, &self.theme, x, scroll, &detail);
            }
            unsafe { EndPaint(window, &paint) };
            return;
        }
        if self.tab.get() == Tab::Fans {
            let [left, top, width, height] = FAN_AGENT_PANEL;
            native::draw_panel(dc, x + left, top - scroll, width, height);
            native::draw_divider(dc, x + left + 20, top + 67 - scroll, width - 40);
            if let Ok(groups) = self.groups.try_borrow() {
                let mut panels = groups
                    .iter()
                    .filter(|group| group.fan_height > 0)
                    .peekable();
                if panels.peek().is_none() {
                    native::draw_panel(dc, x + 24, FAN_TOP - scroll, CARD_WIDTH, EMPTY_HEIGHT);
                    native::draw_controller_icon(dc, x + 48, FAN_TOP + 24 - scroll, 48);
                }
                for panel in panels {
                    let top = panel.fan_y - scroll;
                    native::draw_panel(dc, x + 24, top, fan::LIST_WIDTH, panel.fan_height);
                    native::draw_controller_icon(dc, x + 44, top + 14, 34);
                    native::draw_divider(dc, x + 44, top + 51, fan::LIST_WIDTH - 40);
                    for row in panel.fans.iter().skip(1) {
                        native::draw_divider(
                            dc,
                            x + 44,
                            row.top - scroll - 12,
                            fan::LIST_WIDTH - 40,
                        );
                    }
                }
            }
            self.paint_fan_editor(dc);
            unsafe { EndPaint(window, &paint) };
            return;
        }
        for [left, top, width, height] in [PROFILE_PANEL, GLOBAL_PANEL] {
            native::draw_panel(dc, x + left, top - scroll, width, height);
        }
        if let Ok(groups) = self.groups.try_borrow() {
            if groups.is_empty() {
                native::draw_panel(dc, x + 24, DEVICES_TOP - scroll, CARD_WIDTH, EMPTY_HEIGHT);
                native::draw_controller_icon(dc, x + 48, DEVICES_TOP + 24 - scroll, 48);
            }
            for group in groups.iter() {
                let top = group.y - scroll;
                native::draw_panel(dc, x + 24, top, CARD_WIDTH, group.height);
                native::draw_controller_icon(dc, x + 48, top + 18, 38);
                native::draw_divider(dc, x + 48, top + 72, CARD_WIDTH - 48);
                for row in &group.rows {
                    native::draw_panel(
                        dc,
                        x + 34,
                        row.top - scroll - 3,
                        CARD_WIDTH - 20,
                        row.height,
                    );
                }
            }
        }
        unsafe { EndPaint(window, &paint) };
    }
}

fn matches_lighting_profile(current: &ChannelSettings, saved: &ChannelSettings) -> bool {
    current.keys().chain(saved.keys()).all(|key| {
        current.get(key).copied().unwrap_or_default() == saved.get(key).copied().unwrap_or_default()
    })
}

fn rgb_channel_count(ports: usize) -> String {
    if ports == 1 {
        "1 RGB-Kanal".into()
    } else {
        format!("{ports} RGB-Kanäle")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_status_treats_missing_channels_as_default_settings() {
        let saved = ChannelSettings::from([("controller/1".into(), Setting::default())]);
        let mut current = saved.clone();
        current.insert("controller/2".into(), Setting::default());
        assert!(matches_lighting_profile(&current, &saved));

        current.get_mut("controller/2").unwrap().on = false;
        assert!(!matches_lighting_profile(&current, &saved));
        current.remove("controller/2");
        current.get_mut("controller/1").unwrap().brightness = 42;
        assert!(!matches_lighting_profile(&current, &saved));
        current.insert("controller/1".into(), Setting::default());
        assert!(matches_lighting_profile(&current, &saved));
    }
}

fn confirm(parent: HWND, question: &str) -> bool {
    unsafe {
        MessageBoxW(
            parent,
            wide(question).as_ptr(),
            w!("Beleuchtungsprofil"),
            MB_YESNO | MB_DEFBUTTON2,
        ) == IDYES
    }
}

pub fn run(open_mouse: bool) -> io::Result<()> {
    let instance = unsafe { GetModuleHandleW(null()) };
    let state = Box::new(Window::new());
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hIcon: unsafe { LoadIconW(instance, APP_ICON_RESOURCE_ID as *const u16) },
        hbrBackground: state.theme.background,
        lpszClassName: MAIN_WINDOW_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let window = unsafe {
        CreateWindowExW(
            WS_EX_CONTROLPARENT | WS_EX_COMPOSITED,
            class.lpszClassName,
            w!("NZXT Ctrl"),
            WS_OVERLAPPEDWINDOW | WS_VSCROLL | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            980 + SIDEBAR_WIDTH,
            856,
            null_mut(),
            null_mut(),
            instance,
            std::ptr::from_ref(&*state).cast(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        let dark: i32 = 1;
        SetWindowTheme(window, w!("DarkMode_Explorer"), null());
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            std::ptr::from_ref(&dark).cast(),
            size_of_val(&dark) as u32,
        );
        ShowWindow(window, SW_SHOWNORMAL);
    }
    if let Err(error) = state.search_mouse() {
        state.status(&error.to_string());
    }
    if open_mouse {
        state.open_mouse(window);
    }
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
            -1 => {
                let error = io::Error::last_os_error();
                unsafe { DestroyWindow(window) };
                return Err(error);
            }
            0 => return Ok(()),
            _ => unsafe {
                if IsDialogMessageW(window, &message) == 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            },
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let creation = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize);
        }
        let state = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Window).as_ref();
        if let Some(state) = state {
            match message {
                WM_CREATE => {
                    let Ok(toolbar) = Toolbar::create(window, &state.theme) else {
                        return -1;
                    };
                    let toolbar = state.toolbar.get_or_init(|| toolbar);
                    if SetTimer(window, BATTERY_TIMER_ID, 1000, None) == 0 {
                        return -1;
                    }
                    native::update_power(
                        toolbar.startup_lighting_toggle,
                        state.profiles.borrow().apply_lighting_on_startup(),
                    );
                    state.update_view(window, 0);
                    let active = state
                        .profiles
                        .borrow()
                        .active
                        .clone()
                        .unwrap_or_else(|| "Standard".into());
                    state.update_profile_list(toolbar, &active);
                    if let Err(error) = state
                        .refresh(window)
                        .and_then(|()| state.apply_startup_lighting(window))
                    {
                        state.status(&error.to_string());
                    }
                    match battery_agent::enabled() {
                        Ok(enabled) => {
                            native::update_power(toolbar.mouse_controls.background, enabled)
                        }
                        Err(error) => state.status(&error.to_string()),
                    }
                    if let Some(path) = state.path.as_deref() {
                        let startup = Profiles::configure_fan_agent(path, None).and_then(
                            |(profiles, startup)| {
                                state.profiles.borrow_mut().fan_agent_enabled =
                                    profiles.fan_agent_enabled;
                                startup
                            },
                        );
                        if let Err(error) = startup {
                            state.status(&error.to_string());
                        }
                    }
                    if {
                        let profiles = state.profiles.borrow();
                        profiles.fan_agent_enabled() && !profiles.fans.is_empty()
                    } && let Err(error) = crate::fan_agent::ensure_running()
                    {
                        state.status(&format!(
                            "Lüfter-Agent konnte nicht gestartet werden. {error}"
                        ));
                    }
                    match lighting_startup::has_startup_entry() {
                        Ok(enabled) => {
                            native::update_power(toolbar.windows_lighting_toggle, enabled)
                        }
                        Err(error) => state.status(&format!("Beleuchtungs-Autostart: {error}")),
                    }
                    return 0;
                }
                WM_COMMAND if lparam != 0 => {
                    if let Err(error) = state.command(window, lparam as HWND, wparam >> 16) {
                        state.status(&error.to_string());
                    }
                    return 0;
                }
                WM_TIMER if wparam == FAN_TIMER_ID => {
                    if state.tab.get() == Tab::Fans {
                        state.update_fan_agent_controls();
                    }
                    state.poll_fans(window);
                    return 0;
                }
                WM_TIMER if wparam == BATTERY_TIMER_ID => {
                    let mut client = state.battery_client.borrow_mut();
                    let had_view = client.view.is_some();
                    if let Err(error) = client.connect() {
                        state.status(&error.to_string());
                    }
                    let lost_view = had_view && client.view.is_none();
                    drop(client);
                    if lost_view {
                        state.update_battery(window);
                    }
                    if let Some(toolbar) = state.toolbar.get()
                        && let Ok(enabled) = battery_agent::enabled()
                    {
                        let button = toolbar.mouse_controls.background;
                        if get_text(button) != if enabled { "An" } else { "Aus" } {
                            native::update_power(button, enabled);
                        }
                    }
                    return 0;
                }
                READINGS_READY => {
                    state.update_system_info(window);
                    return 0;
                }
                battery_tray::BATTERY_UPDATE => {
                    state.update_battery(window);
                    return 0;
                }
                OPEN_MOUSE => {
                    state.open_mouse(window);
                    return 0;
                }
                WM_COPYDATA => {
                    let Ok(mut client) = state.battery_client.try_borrow_mut() else {
                        return 0;
                    };
                    let previous = client
                        .view
                        .as_ref()
                        .map(|view| (view.settings, view.settings_revision));
                    if !client.receive(wparam as HWND, lparam) {
                        return 0;
                    }
                    let view = client.view.as_ref().expect("received battery view");
                    let settings = view.settings;
                    let revision = view.settings_revision;
                    let status = view.settings_status.clone();
                    drop(client);
                    if let Some(toolbar) = state.toolbar.get() {
                        if previous.map(|(settings, _)| settings) != Some(settings) {
                            toolbar.mouse_controls.load_settings(settings);
                        }
                        if previous.map(|(_, revision)| revision) != Some(revision) {
                            toolbar.mouse_controls.set_settings_status(&status);
                        }
                    }
                    PostMessageW(window, battery_tray::BATTERY_UPDATE, 0, 0);
                    return 1;
                }
                FAN_AGENT_PREFERENCE_CHANGED => {
                    if let Some(path) = state.path.as_deref() {
                        match Profiles::load(path) {
                            Ok(profiles) => {
                                state.profiles.borrow_mut().fan_agent_enabled =
                                    profiles.fan_agent_enabled;
                                if state.tab.get() == Tab::Fans {
                                    state.update_fan_agent_controls();
                                    state.update_fan_autostart_status();
                                }
                            }
                            Err(error) => state.status(&error.to_string()),
                        }
                    }
                    return 0;
                }
                WM_TIMER => {
                    if let Err(error) = state.commit_brightness(window, wparam as HWND, true) {
                        state.status(&error.to_string());
                    }
                    return 0;
                }
                WM_GETMINMAXINFO => {
                    let sizes = &mut *(lparam as *mut MINMAXINFO);
                    let mut frame = RECT {
                        right: SIDEBAR_WIDTH + WIDTH + 24 + GetSystemMetrics(SM_CXVSCROLL),
                        ..Default::default()
                    };
                    AdjustWindowRectEx(&mut frame, WS_OVERLAPPEDWINDOW, 0, 0);
                    sizes.ptMinTrackSize.x = frame.right - frame.left;
                    sizes.ptMinTrackSize.y = 420;
                    return 0;
                }
                WM_SIZE => {
                    state.position(window, state.scroll.get());
                    return 0;
                }
                WM_MOUSEWHEEL => {
                    let delta = (wparam >> 16) as i16 as i32;
                    state.position(window, state.scroll.get() - delta / 2);
                    return 0;
                }
                WM_VSCROLL => {
                    let offset = match (wparam & 0xffff) as i32 {
                        SB_LINEUP => state.scroll.get() - 42,
                        SB_LINEDOWN => state.scroll.get() + 42,
                        SB_PAGEUP | SB_PAGEDOWN | SB_THUMBTRACK | SB_THUMBPOSITION => {
                            let mut info = SCROLLINFO {
                                cbSize: size_of::<SCROLLINFO>() as u32,
                                fMask: SIF_PAGE | SIF_TRACKPOS,
                                ..Default::default()
                            };
                            GetScrollInfo(window, SB_VERT, &mut info);
                            match (wparam & 0xffff) as i32 {
                                SB_PAGEUP => state.scroll.get() - info.nPage as i32,
                                SB_PAGEDOWN => state.scroll.get() + info.nPage as i32,
                                _ => info.nTrackPos,
                            }
                        }
                        SB_TOP => 0,
                        SB_BOTTOM => state.height.get(),
                        _ => return 0,
                    };
                    state.position(window, offset);
                    return 0;
                }
                WM_PAINT => {
                    state.paint(window);
                    return 0;
                }
                // WM_PAINT fills the background before drawing the cards.
                WM_ERASEBKGND => return 1,
                WM_DRAWITEM => {
                    native::draw_button(&state.theme, &*(lparam as *const DRAWITEMSTRUCT));
                    return 1;
                }
                WM_CTLCOLORSTATIC => return state.theme.label_colors(wparam as _, lparam as _),
                WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                    return state.theme.edit_colors(wparam as _);
                }
                WM_CLOSE if state.tab.get() == Tab::Fans => {
                    let focused = GetFocus();
                    if !focused.is_null() {
                        if let Err(error) = state.command(window, focused, EN_KILLFOCUS as usize) {
                            state.status(&error.to_string());
                            return 0;
                        }
                    }
                }
                WM_DESTROY => {
                    KillTimer(window, FAN_TIMER_ID);
                    KillTimer(window, BATTERY_TIMER_ID);
                    state.system_icon.borrow_mut().take();
                    state.monitor.borrow_mut().take();
                    PostQuitMessage(0);
                    return 0;
                }
                WM_NCDESTROY => {
                    SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                }
                _ => {}
            }
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

pub fn start_uninstall() -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let script = std::env::current_exe()?.with_file_name("maintenance.ps1");
    if !script.is_file() {
        return Err(io::Error::other(format!(
            "Datei fehlt: {}",
            script.display()
        )));
    }
    let answer = unsafe {
        MessageBoxW(
            null_mut(),
            w!("NZXT Ctrl für alle Benutzer deinstallieren und laufende Instanzen beenden?"),
            w!("NZXT Ctrl"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND,
        )
    };
    if answer != IDYES {
        return Ok(());
    }
    let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?)
        .join("System32");
    // Let this executable exit before the elevated worker removes it.
    std::process::Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
        .current_dir(system)
        .creation_flags(CREATE_NO_WINDOW)
        .env("NZXT_MAINTENANCE", script)
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"])
        .arg(r#"$ErrorActionPreference = 'Stop'
            try { & $env:NZXT_MAINTENANCE -Confirmed }
            catch {
                Add-Type -AssemblyName System.Windows.Forms
                [void][Windows.Forms.MessageBox]::Show($_.Exception.Message, 'NZXT Ctrl', 'OK', 'Error')
                exit 1
            }"#)
        .spawn()?;
    Ok(())
}

pub fn show_startup_error(error: &io::Error) {
    let text = wide(&format!("NZXT Ctrl konnte nicht gestartet werden. {error}"));
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            w!("NZXT Ctrl"),
            MB_OK | MB_ICONERROR,
        )
    };
}
