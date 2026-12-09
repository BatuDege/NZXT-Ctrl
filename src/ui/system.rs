use super::native::{self, Theme, wide};
use crate::system_info::{Details, Readings};
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub const CARDS_TOP: i32 = 98;
const IO_TOP: i32 = 372;
const IO_ROW: i32 = 54;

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
    let system_root = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("Windows-Verzeichnis nicht gefunden."))?;
    let powershell =
        PathBuf::from(system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    // Keep the release URL and the SHA-256 from the official release assets in sync.
    let pawnio = r#"
        $ErrorActionPreference = 'Stop'
        if (Get-Service -Name PawnIO -ErrorAction SilentlyContinue) { return }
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
    let source = std::env::current_exe()?;
    let source = source
        .to_str()
        .ok_or_else(|| io::Error::other("Der Programmpfad enthält ungültige Zeichen."))?
        .replace('\'', "''");
    let service = include_str!("../../integration/install-sensor-service.ps1");
    let service = format!("try {{ & {{\n{service}\n}} -SourceExe '{source}' }} catch {{ exit 1 }}");
    let service = service.replace('\'', "''");
    let script = format!(
        r#"
        $ErrorActionPreference = 'Stop'
        & {{ {pawnio} }}
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('{service}'))
        $setup = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile', '-NonInteractive', '-EncodedCommand', $encoded -Verb RunAs -WindowStyle Hidden -Wait -PassThru
        exit $setup.ExitCode
        "#,
    );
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

pub fn bottom(details: &Details) -> i32 {
    let rows = details.adapters.len().max(details.volumes.len()).max(1) as i32;
    IO_TOP + 52 + rows * IO_ROW
}

pub fn paint(dc: HDC, theme: &Theme, x: i32, scroll: i32, load: &Readings, detail: &Details) {
    let hw = &detail.hardware;
    let used = load.ram_bytes.map(|(used, _)| gib(used));
    let available = load
        .ram_bytes
        .map(|(used, total)| gib(total.saturating_sub(used)));
    let cards = [
        (
            "CPU",
            load.cpu,
            [
                (
                    "Temperatur",
                    celsius(hw.cpu_temperature).or_else(|| {
                        if detail.pawnio_missing {
                            Some("PawnIO fehlt".into())
                        } else {
                            detail.cpu_sensor_note.map(String::from)
                        }
                    }),
                ),
                ("Ø-Takt", frequency(detail.cpu_mhz)),
                ("Leistung", watts(hw.cpu_watts)),
            ],
        ),
        (
            "GPU",
            load.gpu,
            [
                ("Temperatur", celsius(hw.gpu_temperature)),
                ("Takt", frequency(hw.gpu_mhz)),
                ("Leistung", watts(hw.gpu_watts)),
            ],
        ),
        (
            "RAM",
            load.ram,
            [
                ("Belegt", used),
                ("Verfügbar", available),
                ("Cache", detail.ram_cache.map(gib)),
            ],
        ),
    ];
    let y = CARDS_TOP - scroll;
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
        for (row, (label, value)) in rows.iter().enumerate() {
            let top = y + 29 + row as i32 * 29;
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

    let top = IO_TOP - scroll;
    let height = bottom(detail) - IO_TOP;
    for (left, title) in [(x + 24, "Netzwerk"), (x + 468, "Laufwerke")] {
        native::draw_panel(dc, left, top, 432, height);
        text(
            dc,
            theme.heading,
            native::TEXT,
            [left + 20, top + 12, 392, 27],
            DT_LEFT,
            title,
        );
    }
    if detail.adapters.is_empty() {
        text(
            dc,
            theme.small,
            native::MUTED,
            [x + 44, top + 48, 392, 22],
            DT_LEFT,
            "Kein aktiver Netzwerkadapter",
        );
    }
    for (i, adapter) in detail.adapters.iter().enumerate() {
        let y = top + 43 + i as i32 * IO_ROW;
        let (download, upload) = adapter
            .rate
            .map(|(rx, tx)| (rate(rx), rate(tx)))
            .unwrap_or_else(|| ("—".into(), "—".into()));
        native::draw_divider(dc, x + 44, y, 392);
        text(
            dc,
            theme.normal,
            native::TEXT,
            [x + 44, y + 4, 392, 22],
            DT_LEFT,
            &adapter.name,
        );
        let values = format!("{}   ·   ↓ {download}   ↑ {upload}", adapter.address);
        text(
            dc,
            theme.small,
            native::MUTED,
            [x + 44, y + 27, 392, 22],
            DT_LEFT,
            &values,
        );
    }
    if detail.volumes.is_empty() {
        text(
            dc,
            theme.small,
            native::MUTED,
            [x + 488, top + 48, 392, 22],
            DT_LEFT,
            "Keine lokalen Laufwerke",
        );
    }
    for (i, volume) in detail.volumes.iter().enumerate() {
        let y = top + 43 + i as i32 * IO_ROW;
        let used = volume.total - volume.free;
        let name = match volume.solid_state {
            Some(true) => format!("{}:  ·  SSD", volume.letter),
            Some(false) => format!("{}:  ·  HDD", volume.letter),
            None => format!("{}:", volume.letter),
        };
        native::draw_divider(dc, x + 488, y, 392);
        text(
            dc,
            theme.normal,
            native::TEXT,
            [x + 488, y + 4, 70, 22],
            DT_LEFT,
            &name,
        );
        let values = format!("{} belegt   ·   {} frei", gib(used), gib(volume.free));
        text(
            dc,
            theme.small,
            native::MUTED,
            [x + 564, y + 4, 316, 22],
            DT_RIGHT,
            &values,
        );
        let width = (392.0 * used as f64 / volume.total as f64).round() as i32;
        bar(dc, x + 488, y + 34, 392, native::BORDER);
        bar(dc, x + 488, y + 34, width, native::ACCENT);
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
