use tray_icon::{Icon, TrayIcon};

use windows_sys::Win32::UI::Shell::{
    NIF_GUID, NIF_INFO, NIIF_WARNING, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::core::GUID;

pub const TRAY_GUID: u128 = 0xc2aa1515_0da8_48f2_b889_9876d757d742;
pub const WARNING_GUID: u128 = 0x7d8cb830_9284_44a0_93e4_2d121eef61b6;

pub fn notify_low_battery(tray: &TrayIcon, guid: u128, percent: u16) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: tray.window_handle(),
        uFlags: NIF_GUID | NIF_INFO,
        guidItem: GUID::from_u128(guid),
        dwInfoFlags: NIIF_WARNING,
        ..Default::default()
    };
    for (out, unit) in data
        .szInfoTitle
        .iter_mut()
        .zip("NZXT Lift Elite".encode_utf16())
    {
        *out = unit;
    }
    for (out, unit) in data
        .szInfo
        .iter_mut()
        .zip(format!("Niedriger Akkustand: {percent} %").encode_utf16())
    {
        *out = unit;
    }
    // The tray owns the window handle for the duration of this call.
    (unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }) != 0
}

const SIZE: usize = 32;
const FILL_LEFT: usize = 4;
const FILL_WIDTH: usize = 22;

fn fill_rect(
    pixels: &mut [u8],
    x: std::ops::Range<usize>,
    y: std::ops::Range<usize>,
    color: [u8; 4],
) {
    for row in y {
        let start = (row * SIZE + x.start) * 4;
        let end = (row * SIZE + x.end) * 4;
        for pixel in pixels[start..end].chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
    }
}

pub fn battery_color(percentage: u16) -> [u8; 4] {
    match percentage {
        51..=100 => [34, 197, 94, 255],
        26..=50 => [234, 179, 8, 255],
        11..=25 => [249, 115, 22, 255],
        _ => [239, 68, 68, 255],
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct IconState {
    pub percentage: Option<u16>,
    pub charging: bool,
    pub stale: bool,
}

impl IconState {
    fn color(self) -> [u8; 4] {
        match self {
            Self {
                stale: false,
                percentage: Some(_),
                charging: true,
            } => [59, 130, 246, 255],
            Self {
                stale: false,
                percentage: Some(percentage),
                ..
            } => battery_color(percentage),
            _ => [120, 128, 140, 255],
        }
    }
}

pub fn create_icon(state: IconState) -> Result<Icon, tray_icon::BadIcon> {
    Icon::from_rgba(draw_battery(state), SIZE as u32, SIZE as u32)
}

fn draw_battery(state: IconState) -> Vec<u8> {
    let mut pixels = vec![0; SIZE * SIZE * 4];
    let outline = [156, 163, 175, 255];
    let background = [32, 36, 44, 255];

    fill_rect(&mut pixels, 28..31, 12..20, outline);
    fill_rect(&mut pixels, 2..28, 8..24, outline);
    fill_rect(
        &mut pixels,
        FILL_LEFT..FILL_LEFT + FILL_WIDTH,
        10..22,
        background,
    );

    if let Some(percentage) = state.percentage {
        let percentage = usize::from(percentage.min(100));
        // Reserve completely empty and completely full for 0% and 100%.
        let width = match percentage {
            0 => 0,
            100 => FILL_WIDTH,
            _ => ((percentage * FILL_WIDTH + 50) / 100).clamp(1, FILL_WIDTH - 1),
        };
        fill_rect(
            &mut pixels,
            FILL_LEFT..FILL_LEFT + width,
            10..22,
            state.color(),
        );
    }

    if state.charging && !state.stale && state.percentage.is_some() {
        let bolt = [
            (16..19, 10..12),
            (14..17, 12..14),
            (12..20, 14..16),
            (15..18, 16..18),
            (13..16, 18..20),
            (12..14, 20..22),
        ];
        for (x, y) in bolt {
            fill_rect(&mut pixels, x, y, [255, 220, 40, 255]);
        }
    }

    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_fill_tracks_the_percentage() {
        for (percentage, expected_width) in [
            (None, 0),
            (Some(0), 0),
            (Some(1), 1),
            (Some(50), FILL_WIDTH / 2),
            (Some(99), FILL_WIDTH - 1),
            (Some(100), FILL_WIDTH),
        ] {
            let state = IconState {
                percentage,
                ..IconState::default()
            };
            let pixels = draw_battery(state);
            let start = (16 * SIZE + FILL_LEFT) * 4;
            let fill_width = pixels[start..start + FILL_WIDTH * 4]
                .chunks_exact(4)
                .take_while(|pixel| *pixel == state.color())
                .count();
            assert_eq!(fill_width, expected_width, "{percentage:?}");
        }
    }

    #[test]
    fn battery_colors_change_at_the_requested_boundaries() {
        for (range, color) in [
            (0..=10, [239, 68, 68, 255]),
            (11..=25, [249, 115, 22, 255]),
            (26..=50, [234, 179, 8, 255]),
            (51..=100, [34, 197, 94, 255]),
        ] {
            for percentage in range {
                assert_eq!(battery_color(percentage), color, "{percentage} %");
            }
        }
    }

    #[test]
    fn charging_overrides_percentage_color_for_current_readings() {
        let mut state = IconState {
            percentage: Some(10),
            charging: true,
            stale: false,
        };
        assert_eq!(state.color(), [59, 130, 246, 255]);
        state.stale = true;
        assert_eq!(state.color(), IconState::default().color());
    }
}
