pub const REPORT_LEN: usize = 64;
pub const COLOR_REPORT_ID: u8 = 0x2a;

#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Color {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Color {
    pub const BLACK: Self = Self {
        red: 0,
        green: 0,
        blue: 0,
    };
    #[cfg(windows)]
    pub const DEFAULT: Self = Self {
        red: 123,
        green: 146,
        blue: 255,
    };

    pub fn dimmed(self, percent: u8) -> Self {
        let scale =
            |component: u8| ((u16::from(component) * u16::from(percent.min(100)) + 50) / 100) as u8;
        Self {
            red: scale(self.red),
            green: scale(self.green),
            blue: scale(self.blue),
        }
    }
}

// NZXT 2A 04 lighting report. The report ID is the first byte on Windows.
pub fn fixed_color_report(channel: u8, color: Color) -> [u8; REPORT_LEN] {
    let mask = 1 << (channel - 1);
    let mut report = [0; REPORT_LEN];
    report[..10].copy_from_slice(&[
        COLOR_REPORT_ID,
        0x04,
        mask,
        mask,
        0x00,
        0x32,
        0x00,
        color.green,
        color.red,
        color.blue,
    ]);
    report[56] = 1; // One color in the palette.
    report[58] = 8; // Fixed field in this report format.
    report[59] = 3; // Size of one GRB color.
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_color_encodes_one_channel_and_grb_palette() {
        let color = Color {
            red: 0xab,
            green: 0xcd,
            blue: 0xef,
        }
        .dimmed(50);
        let report = fixed_color_report(6, color);
        assert_eq!(
            &report[..10],
            &[0x2a, 4, 0x20, 0x20, 0, 0x32, 0, 103, 86, 120]
        );
        assert_eq!(&report[10..56], &[0; 46]);
        assert_eq!(&report[56..], &[1, 0, 8, 3, 0, 0, 0, 0]);
    }

    #[test]
    fn zero_brightness_and_off_send_black() {
        let color = Color {
            red: 255,
            green: 255,
            blue: 255,
        };
        assert_eq!(
            fixed_color_report(1, color.dimmed(0)),
            fixed_color_report(1, Color::BLACK)
        );
    }
}
