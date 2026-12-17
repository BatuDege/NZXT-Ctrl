use super::fan::FanOverview;
use super::native::{self, Layout, Theme, set_text, wide};
use crate::system_info::{Details, Readings};
use crate::tray::Battery;
use std::cell::Cell;
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub const CARDS_TOP: i32 = 98;
pub const OVERVIEW_BOTTOM: i32 = CARDS_TOP + 100;
const LOAD_TOP: i32 = 210;
pub const TRAY_PANEL: [i32; 4] = [24, 348, 876, 54];
const DETAILS_TOP: i32 = 416;
const HEADER_HEIGHT: i32 = 39;
const IO_ROW: i32 = 54;

pub(super) struct Sections {
    headers: [(Layout, HWND); 3],
    expanded: Cell<[bool; 3]>,
    setup_layout: Layout,
    pub pawnio: HWND,
    pub fan_agent: HWND,
}

impl Sections {
    const TITLES: [&str; 3] = ["Netzwerk", "Laufwerke", "Sensor-Setup"];

    pub fn create(parent: HWND, theme: &Theme) -> io::Result<Self> {
        let header = |title| -> io::Result<_> {
            let mut layout = Layout::new(parent, false);
            let button = layout.button(
                &format!("▸  {title}"),
                [24, 0, 876, HEADER_HEIGHT],
                theme.normal,
                false,
            )?;
            native::align_button_left(button);
            Ok((layout, button))
        };
        let headers = [
            header(Self::TITLES[0])?,
            header(Self::TITLES[1])?,
            header(Self::TITLES[2])?,
        ];
        let mut setup_layout = Layout::new(parent, true);
        let pawnio = setup_layout.button(
            "PawnIO installieren",
            [44, HEADER_HEIGHT + 74, 240, 34],
            theme.normal,
            false,
        )?;
        let fan_agent = setup_layout.button(
            "Lüfter-Agent installieren",
            [296, HEADER_HEIGHT + 74, 240, 34],
            theme.normal,
            false,
        )?;
        setup_layout.show(false);
        Ok(Self {
            headers,
            expanded: Cell::new([false; 3]),
            setup_layout,
            pawnio,
            fan_agent,
        })
    }

    pub fn toggle(&self, source: HWND) -> bool {
        let Some(index) = self
            .headers
            .iter()
            .position(|(_, button)| *button == source)
        else {
            return false;
        };
        let mut expanded = self.expanded.get();
        expanded[index] = !expanded[index];
        self.expanded.set(expanded);
        let marker = if expanded[index] { '▾' } else { '▸' };
        set_text(source, &format!("{marker}  {}", Self::TITLES[index]));
        true
    }

    pub fn show(&self, visible: bool) {
        for (layout, _) in &self.headers {
            layout.show(visible);
        }
        if !visible {
            self.setup_layout.show(false);
        }
    }

    pub fn setup_expanded(&self) -> bool {
        self.expanded.get()[2]
    }

    fn geometry(&self, detail: &Details) -> ([(i32, i32); 3], i32) {
        let heights = [
            12 + detail.adapters.len().max(1) as i32 * IO_ROW,
            12 + detail.volumes.len().max(1) as i32 * IO_ROW,
            122,
        ];
        let mut top = DETAILS_TOP;
        let panels = std::array::from_fn(|index| {
            let height = if self.expanded.get()[index] {
                heights[index]
            } else {
                0
            };
            let section = (top, height);
            top += HEADER_HEIGHT + height + 10;
            section
        });
        (panels, top - 10)
    }

    pub fn bottom(&self, detail: &Details) -> i32 {
        self.geometry(detail).1
    }

    pub fn position(&self, detail: &Details, left: i32, scroll: i32) {
        let (panels, _) = self.geometry(detail);
        for ((layout, _), (top, _)) in self.headers.iter().zip(panels) {
            layout.position(left, scroll - top);
        }
        self.setup_layout.position(left, scroll - panels[2].0);
    }

    pub fn paint(&self, dc: HDC, theme: &Theme, x: i32, scroll: i32, detail: &Details) {
        let (panels, _) = self.geometry(detail);
        for (index, (top, height)) in panels.into_iter().enumerate() {
            if height == 0 {
                continue;
            }
            let top = top + HEADER_HEIGHT - scroll;
            native::draw_panel(dc, x + 24, top, 876, height);
            match index {
                0 => paint_network(dc, theme, x, top, detail),
                1 => paint_drives(dc, theme, x, top, detail),
                _ => paint_sensors(dc, theme, x, top, detail),
            }
        }
    }
}

pub fn fan_gpu_status(details: &Details) -> String {
    if details.hardware_sampled.is_none() {
        "Sensor wird geprüft …".into()
    } else if let Some(temp) = details.hardware.gpu_temperature {
        format!("Verfügbar · {temp:.1} °C")
    } else {
        "Keine Sensordaten".into()
    }
}

pub fn fan_sensor_status(details: &Details, installing: bool) -> String {
    if installing {
        "Einrichtung läuft · Windows-Abfragen bestätigen".into()
    } else if details.hardware_sampled.is_none() {
        "Sensor wird geprüft …".into()
    } else if let Some(temp) = details.hardware.cpu_temperature {
        format!("Verfügbar · {temp:.1} °C")
    } else {
        let reason = cpu_sensor_status(details);
        format!("{reason} · CPU-Kurven nutzen 100 % als Ersatz")
    }
}

pub fn sensor_setup_label(details: &Details) -> Option<&'static str> {
    if details.pawnio_missing {
        Some("PawnIO installieren")
    } else if details.cpu_sensor_note == Some("Dienst fehlt")
        && crate::sensor_service::supports_cpu_temperature()
    {
        Some("Sensor-Dienst einrichten")
    } else {
        None
    }
}

pub fn install_cpu_sensors() -> io::Result<Child> {
    let pawnio = pawnio_setup_script(false);
    let source = std::env::current_exe()?;
    let source = source
        .to_str()
        .ok_or_else(|| io::Error::other("Der Programmpfad enthält ungültige Zeichen."))?
        .replace('\'', "''");
    run_sensor_setup(&pawnio, &format!("-SourceExe '{source}'"))
}

pub(super) fn setup_pawnio() -> io::Result<Child> {
    let reinstall = !crate::sensor_service::pawnio_missing();
    run_setup(&pawnio_setup_script(reinstall))
}

fn pawnio_setup_script(reinstall: bool) -> String {
    let check = if reinstall {
        ""
    } else {
        "if (Get-Service -Name PawnIO -ErrorAction SilentlyContinue) { return }"
    };
    // Keep the release URL and the SHA-256 from the official release assets in sync.
    let pawnio = r#"
        $ErrorActionPreference = 'Stop'
        $folder = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
        New-Item -ItemType Directory -Path $folder | Out-Null
        try {
            $installer = Join-Path $folder 'PawnIO_setup.exe'
            Invoke-WebRequest -UseBasicParsing -TimeoutSec 120 -Uri 'https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe' -OutFile $installer
            if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ne '1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032') {
                throw 'Unexpected installer checksum.'
            }
            $setup = Start-Process -FilePath $installer -Verb RunAs -Wait -PassThru
            if ($setup.ExitCode -ne 0 -or -not (Get-Service -Name PawnIO -ErrorAction SilentlyContinue)) {
                throw 'PawnIO setup did not complete.'
            }
        } finally {
            Remove-Item -LiteralPath $installer -ErrorAction SilentlyContinue
            [IO.Directory]::Delete($folder)
        }
    "#;
    format!("{check}\n{pawnio}")
}

pub fn uninstall_sensor_service() -> io::Result<Child> {
    run_sensor_setup("", "-Uninstall")
}

fn run_sensor_setup(before_elevation: &str, service_args: &str) -> io::Result<Child> {
    let service = include_str!("../../integration/install-sensor-service.ps1");
    let service = format!("try {{ & {{\n{service}\n}} {service_args} }} catch {{ exit 1 }}");
    let service = service.replace('\'', "''");
    let script = format!(
        r#"
        $ErrorActionPreference = 'Stop'
        & {{ {before_elevation} }}
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('{service}'))
        $setup = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile', '-NonInteractive', '-EncodedCommand', $encoded -Verb RunAs -WindowStyle Hidden -Wait -PassThru
        exit $setup.ExitCode
        "#,
    );
    run_setup(&script)
}

fn run_setup(script: &str) -> io::Result<Child> {
    let system_root = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("Windows-Verzeichnis nicht gefunden."))?;
    let powershell =
        PathBuf::from(system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "try { $reader = [IO.StreamReader]::new([Console]::OpenStandardInput(), [Text.Encoding]::UTF8); & ([scriptblock]::Create($reader.ReadToEnd())) } catch { exit 1 }",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(script.as_bytes())?;
    Ok(child)
}

pub fn paint_overview(
    dc: HDC,
    theme: &Theme,
    x: i32,
    scroll: i32,
    detail: &Details,
    fans: FanOverview,
    battery: Option<&Battery>,
) {
    let hw = &detail.hardware;
    let (fan_value, fan_note) = fans.labels();
    let (battery_value, battery_note) = battery.map_or_else(
        || ("—".into(), "Keine Mausdaten"),
        |battery| {
            (
                format!("{} %", battery.percent),
                if battery.charging {
                    "Lädt"
                } else {
                    battery.connection.as_str()
                },
            )
        },
    );
    let cards = [
        (
            "CPU-Temperatur",
            celsius(hw.cpu_temperature).unwrap_or_else(|| "—".into()),
            cpu_sensor_status(detail).into(),
        ),
        (
            "GPU-Temperatur",
            celsius(hw.gpu_temperature).unwrap_or_else(|| "—".into()),
            gpu_sensor_status(detail).into(),
        ),
        ("Lüfterstatus", fan_value, fan_note),
        ("Mausakku", battery_value, battery_note.into()),
    ];
    let top = CARDS_TOP - scroll;
    for (index, (title, value, note)) in cards.iter().enumerate() {
        let left = x + 24 + index as i32 * 222;
        native::draw_panel(dc, left, top, 210, OVERVIEW_BOTTOM - CARDS_TOP);
        text(
            dc,
            theme.small,
            native::MUTED,
            [left + 16, top + 8, 178, 21],
            DT_LEFT,
            title,
        );
        text(
            dc,
            theme.title,
            native::TEXT,
            [left + 16, top + 28, 178, 42],
            DT_LEFT,
            value,
        );
        text(
            dc,
            theme.small,
            native::MUTED,
            [left + 16, top + 71, 178, 21],
            DT_LEFT,
            note,
        );
    }
}

fn cpu_sensor_status(detail: &Details) -> &'static str {
    if detail.hardware.cpu_temperature.is_some() {
        "CPU-Paket"
    } else if detail.pawnio_missing {
        "PawnIO fehlt"
    } else {
        detail.cpu_sensor_note.unwrap_or("Keine Sensordaten")
    }
}

fn gpu_sensor_status(detail: &Details) -> &'static str {
    if detail.hardware.gpu_temperature.is_some() {
        "GPU-Sensor"
    } else {
        "Keine Sensordaten"
    }
}

pub fn paint_load(dc: HDC, theme: &Theme, x: i32, scroll: i32, load: &Readings, detail: &Details) {
    let hw = &detail.hardware;
    let used = load.ram_bytes.map(|(used, _)| gib(used));
    let available = load
        .ram_bytes
        .map(|(used, total)| gib(total.saturating_sub(used)));
    let cards = [
        (
            "CPU",
            load.cpu,
            &[
                ("Ø-Takt", frequency(detail.cpu_mhz)),
                ("Leistung", watts(hw.cpu_watts)),
            ][..],
        ),
        (
            "GPU",
            load.gpu,
            &[
                ("Takt", frequency(hw.gpu_mhz)),
                ("Leistung", watts(hw.gpu_watts)),
            ][..],
        ),
        (
            "RAM",
            load.ram,
            &[
                ("Belegt", used),
                ("Verfügbar", available),
                ("Cache", detail.ram_cache.map(gib)),
            ][..],
        ),
    ];
    let y = LOAD_TOP - scroll;
    for (index, (name, value, rows)) in cards.iter().enumerate() {
        let left = x + 24 + index as i32 * 296;
        native::draw_panel(dc, left, y, 284, 126);
        text(
            dc,
            theme.normal,
            native::TEXT,
            [left + 16, y + 9, 86, 23],
            DT_CENTER,
            name,
        );
        ring(dc, theme, left + 59, y + 76, *value);
        let first = if rows.len() == 2 { 43 } else { 29 };
        for (row, (label, value)) in rows.iter().enumerate() {
            let top = y + first + row as i32 * 29;
            text(
                dc,
                theme.small,
                native::MUTED,
                [left + 109, top, 72, 22],
                DT_LEFT,
                label,
            );
            text(
                dc,
                theme.normal,
                native::TEXT,
                [left + 181, top, 87, 22],
                DT_RIGHT,
                value.as_deref().unwrap_or("—"),
            );
        }
    }
}

fn paint_network(dc: HDC, theme: &Theme, x: i32, top: i32, detail: &Details) {
    if detail.adapters.is_empty() {
        text(
            dc,
            theme.normal,
            native::MUTED,
            [x + 44, top + 16, 836, 30],
            DT_LEFT,
            "Kein aktiver Netzwerkadapter",
        );
    }
    for (i, adapter) in detail.adapters.iter().enumerate() {
        let y = top + 6 + i as i32 * IO_ROW;
        let (download, upload) = adapter
            .rate
            .map(|(rx, tx)| (rate(rx), rate(tx)))
            .unwrap_or_else(|| ("—".into(), "—".into()));
        if i > 0 {
            native::draw_divider(dc, x + 44, y, 836);
        }
        text(
            dc,
            theme.normal,
            native::TEXT,
            [x + 44, y + 4, 836, 22],
            DT_LEFT,
            &adapter.name,
        );
        text(
            dc,
            theme.small,
            native::MUTED,
            [x + 44, y + 27, 836, 22],
            DT_LEFT,
            &format!("{}   ·   ↓ {download}   ↑ {upload}", adapter.address),
        );
    }
}

fn paint_drives(dc: HDC, theme: &Theme, x: i32, top: i32, detail: &Details) {
    if detail.volumes.is_empty() {
        text(
            dc,
            theme.normal,
            native::MUTED,
            [x + 44, top + 16, 836, 30],
            DT_LEFT,
            "Keine lokalen Laufwerke",
        );
    }
    for (i, volume) in detail.volumes.iter().enumerate() {
        let y = top + 6 + i as i32 * IO_ROW;
        let used = volume.total.saturating_sub(volume.free);
        let name = match volume.solid_state {
            Some(true) => format!("{}:  ·  SSD", volume.letter),
            Some(false) => format!("{}:  ·  HDD", volume.letter),
            None => format!("{}:", volume.letter),
        };
        if i > 0 {
            native::draw_divider(dc, x + 44, y, 836);
        }
        text(
            dc,
            theme.normal,
            native::TEXT,
            [x + 44, y + 4, 98, 22],
            DT_LEFT,
            &name,
        );
        text(
            dc,
            theme.small,
            native::MUTED,
            [x + 148, y + 4, 732, 22],
            DT_RIGHT,
            &format!("{} belegt   ·   {} frei", gib(used), gib(volume.free)),
        );
        let width = if volume.total == 0 {
            0
        } else {
            (836.0 * used as f64 / volume.total as f64).round() as i32
        };
        bar(dc, x + 44, y + 34, 836, native::BORDER);
        bar(dc, x + 44, y + 34, width, native::ACCENT);
    }
}

fn paint_sensors(dc: HDC, theme: &Theme, x: i32, top: i32, detail: &Details) {
    let cpu = if detail.hardware.cpu_temperature.is_some() {
        "Temperatursensor verfügbar"
    } else {
        cpu_sensor_status(detail)
    };
    let gpu = if detail.hardware.gpu_temperature.is_some() {
        "Temperatursensor verfügbar"
    } else {
        gpu_sensor_status(detail)
    };
    for (index, (sensor, status)) in [("CPU", cpu), ("GPU", gpu)].into_iter().enumerate() {
        let y = top + 12 + index as i32 * 29;
        text(
            dc,
            theme.normal,
            native::TEXT,
            [x + 44, y, 56, 24],
            DT_LEFT,
            sensor,
        );
        text(
            dc,
            theme.small,
            native::MUTED,
            [x + 100, y, 526, 24],
            DT_LEFT,
            status,
        );
    }
}

fn ring(dc: HDC, theme: &Theme, x: i32, y: i32, value: Option<u8>) {
    arc(dc, x, y, native::BORDER, -360.0);
    if let Some(value) = value.filter(|&value| value > 0) {
        arc(dc, x, y, native::ACCENT, f32::from(value) * -3.6);
    }
    let label = value.map_or_else(|| "—".into(), |value| format!("{value} %"));
    text(
        dc,
        theme.heading,
        native::TEXT,
        [x - 37, y - 16, 74, 32],
        DT_CENTER,
        &label,
    );
}

fn arc(dc: HDC, x: i32, y: i32, color: u32, sweep: f32) {
    const RADIUS: i32 = 34;
    unsafe {
        let pen = CreatePen(PS_SOLID, 6, color);
        if !pen.is_null() {
            let old = SelectObject(dc, pen);
            MoveToEx(dc, x, y - RADIUS, null_mut());
            AngleArc(dc, x, y, RADIUS as u32, 90.0, sweep);
            SelectObject(dc, old);
            DeleteObject(pen);
        }
    }
}

fn bar(dc: HDC, x: i32, y: i32, width: i32, color: u32) {
    if width > 0 {
        unsafe {
            let old = SetDCBrushColor(dc, color);
            FillRect(
                dc,
                &RECT {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + 4,
                },
                GetStockObject(DC_BRUSH),
            );
            SetDCBrushColor(dc, old);
        }
    }
}

pub(super) fn text(
    dc: HDC,
    font: HFONT,
    color: u32,
    [x, y, w, h]: [i32; 4],
    alignment: u32,
    value: &str,
) {
    let mut rect = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    let value = wide(value);
    unsafe {
        let old_font = SelectObject(dc, font);
        let old_color = SetTextColor(dc, color);
        let old_mode = SetBkMode(dc, TRANSPARENT as i32);
        DrawTextW(
            dc,
            value.as_ptr(),
            -1,
            &mut rect,
            alignment | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SetBkMode(dc, old_mode);
        SetTextColor(dc, old_color);
        SelectObject(dc, old_font);
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / 1_073_741_824.0).replace('.', ",")
}

fn frequency(mhz: Option<u32>) -> Option<String> {
    mhz.map(|value| format!("{:.2} GHz", f64::from(value) / 1000.0).replace('.', ","))
}

fn celsius(value: Option<f64>) -> Option<String> {
    value.map(|value| format!("{value:.0} °C"))
}

fn watts(value: Option<f64>) -> Option<String> {
    value.map(|value| format!("{value:.1} W").replace('.', ","))
}

fn rate(bytes_per_second: f64) -> String {
    if bytes_per_second >= 1_000_000.0 {
        format!("{:.1} MB/s", bytes_per_second / 1_000_000.0).replace('.', ",")
    } else {
        format!("{:.0} kB/s", bytes_per_second / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use windows_sys::core::w;

    #[test]
    fn fan_gpu_status_is_independent_of_cpu_setup() {
        let mut details = Details::default();
        assert_eq!(fan_gpu_status(&details), "Sensor wird geprüft …");
        details.hardware_sampled = Some(std::time::Instant::now());
        details.pawnio_missing = true;
        assert_eq!(fan_gpu_status(&details), "Keine Sensordaten");
        details.hardware.gpu_temperature = Some(56.5);
        assert_eq!(fan_gpu_status(&details), "Verfügbar · 56.5 °C");
    }

    #[test]
    fn reinstall_runs_verified_installer_even_with_registered_driver() {
        assert!(pawnio_setup_script(false).contains("{ return }"));
        let script = pawnio_setup_script(true);
        assert!(!script.contains("{ return }"));
        assert!(script.contains("Get-FileHash"));
        assert!(script.contains("Start-Process -FilePath $installer"));
    }

    #[test]
    fn fan_sensor_setup_tracks_missing_driver_installation_and_temperature() {
        let mut details = Details::default();
        assert_eq!(fan_sensor_status(&details, false), "Sensor wird geprüft …");
        details.hardware_sampled = Some(std::time::Instant::now());
        details.pawnio_missing = true;
        details.cpu_sensor_note = Some("Dienst fehlt");
        assert_eq!(sensor_setup_label(&details), Some("PawnIO installieren"));
        assert!(fan_sensor_status(&details, false).starts_with("PawnIO fehlt"));
        assert!(fan_sensor_status(&details, true).starts_with("Einrichtung läuft"));
        details.pawnio_missing = false;
        assert!(fan_sensor_status(&details, false).starts_with("Dienst fehlt"));
        details.cpu_sensor_note = None;
        details.hardware.cpu_temperature = Some(42.0);
        assert_eq!(sensor_setup_label(&details), None);
        assert_eq!(fan_sensor_status(&details, false), "Verfügbar · 42.0 °C");
    }

    #[test]
    fn opening_details_moves_following_headers_and_closing_reclaims_space() {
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
        let sections = Sections::create(parent, &theme).unwrap();
        let detail = Details::default();
        let (collapsed, collapsed_bottom) = sections.geometry(&detail);
        assert!(collapsed.iter().all(|(_, height)| *height == 0));
        let network = sections.headers[0].1;
        assert!(sections.toggle(network));
        assert!(sections.toggle(sections.headers[2].1));
        let (expanded, expanded_bottom) = sections.geometry(&detail);
        assert_eq!(expanded[1].0 - collapsed[1].0, expanded[0].1);
        assert_eq!(
            expanded_bottom - collapsed_bottom,
            expanded[0].1 + expanded[2].1
        );
        assert!(sections.setup_expanded());
        sections.toggle(network);
        assert_eq!(sections.bottom(&detail), collapsed_bottom + expanded[2].1);
        unsafe { DestroyWindow(parent) };
    }
}
