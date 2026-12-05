use crate::lighting::REPORT_LEN;

pub const FAN_CHANNELS: u8 = 3;
pub const DUTY_REPORT_ID: u8 = 0x62;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
pub enum FanMode {
    #[default]
    Manual,
    Cpu,
    Gpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(windows, derive(serde::Serialize, serde::Deserialize))]
pub struct FanSettings {
    pub mode: FanMode,
    pub manual_duty: u8,
    pub points: [(u8, u8); 4],
}

impl Default for FanSettings {
    fn default() -> Self {
        Self {
            mode: FanMode::Manual,
            manual_duty: 50,
            points: [(40, 40), (55, 55), (70, 75), (85, 100)],
        }
    }
}

impl FanSettings {
    pub fn valid(self) -> bool {
        self.manual_duty <= 100
            && self
                .points
                .iter()
                .all(|&(temp, duty)| temp <= 110 && duty <= 100)
            && self
                .points
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0 && pair[0].1 <= pair[1].1)
    }

    pub fn temperature(self, cpu: Option<f64>, gpu: Option<f64>) -> Option<f64> {
        match self.mode {
            FanMode::Manual => None,
            FanMode::Cpu => cpu,
            FanMode::Gpu => gpu,
        }
        .filter(|value| (-20.0..=125.0).contains(value))
    }

    pub fn duty(self, temperature: Option<f64>) -> u8 {
        if self.mode == FanMode::Manual {
            return self.manual_duty;
        }
        let Some(temperature) = temperature else {
            return 100;
        };
        let (first_temp, first_duty) = self.points[0];
        if temperature <= f64::from(first_temp) {
            return first_duty;
        }
        for &[(low_temp, low_duty), (high_temp, high_duty)] in
            self.points.as_slice().array_windows()
        {
            if temperature <= f64::from(high_temp) {
                let fraction =
                    (temperature - f64::from(low_temp)) / f64::from(high_temp - low_temp);
                return (f64::from(low_duty) + fraction * f64::from(high_duty - low_duty)).round()
                    as u8;
            }
        }
        self.points[3].1
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct FanStatus {
    pub rpm: u16,
    pub duty: u8,
}

// Smart Device V2 HID protocol, as documented by liquidctl's smart_device.py.
pub fn duty_report(channel: u8, duty: u8) -> Option<[u8; REPORT_LEN]> {
    if !(1..=FAN_CHANNELS).contains(&channel) || duty > 100 {
        return None;
    }
    let index = usize::from(channel - 1);
    let mut report = [0; REPORT_LEN];
    report[..3].copy_from_slice(&[DUTY_REPORT_ID, 1, 1 << index]);
    report[3 + index] = duty;
    Some(report)
}

pub fn parse_status(report: &[u8]) -> Option<[FanStatus; FAN_CHANNELS as usize]> {
    if !report.starts_with(&[0x67, 0x02]) || report.len() < 40 + usize::from(FAN_CHANNELS) {
        return None;
    }
    Some(std::array::from_fn(|index| {
        let rpm = 24 + 2 * index;
        FanStatus {
            rpm: u16::from_le_bytes([report[rpm], report[rpm + 1]]),
            duty: report[40 + index],
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_only_the_selected_sensor_and_interpolates_between_points() {
        let mut settings = FanSettings::default();
        assert!(settings.valid());
        assert_eq!(settings.duty(None), 50);

        settings.mode = FanMode::Cpu;
        let cpu = Some(62.5);
        let gpu = Some(32.0);
        assert_eq!(settings.duty(settings.temperature(cpu, gpu)), 65);
        assert_eq!(settings.duty(settings.temperature(None, gpu)), 100);

        settings.mode = FanMode::Gpu;
        assert_eq!(settings.duty(settings.temperature(cpu, gpu)), 40);
        assert_eq!(settings.duty(settings.temperature(cpu, Some(55.0))), 55);
        assert_eq!(settings.duty(settings.temperature(cpu, Some(95.0))), 100);
        assert_eq!(
            settings.duty(settings.temperature(cpu, Some(f64::NAN))),
            100
        );
    }

    #[test]
    fn rejects_duplicate_temperatures_and_decreasing_duty() {
        let mut settings = FanSettings::default();
        settings.points[1].0 = settings.points[0].0;
        assert!(!settings.valid());
        settings.points[1] = (55, 39);
        assert!(!settings.valid());
        settings.points[1] = (55, 101);
        assert!(!settings.valid());
    }

    #[test]
    fn encodes_one_fan_at_a_time() {
        for (channel, expected) in [
            (1, [0x62, 1, 1, 73, 0, 0]),
            (2, [0x62, 1, 2, 0, 73, 0]),
            (3, [0x62, 1, 4, 0, 0, 73]),
        ] {
            let report = duty_report(channel, 73).unwrap();
            assert_eq!(report[..6], expected);
            assert!(report[6..].iter().all(|byte| *byte == 0));
        }
        assert!(duty_report(0, 50).is_none());
        assert!(duty_report(4, 50).is_none());
        assert!(duty_report(1, 101).is_none());
    }

    #[test]
    fn reads_rpm_and_duty_from_the_status_report() {
        let mut report = [0; REPORT_LEN];
        report[..2].copy_from_slice(&[0x67, 2]);
        report[24..30].copy_from_slice(&[0xdc, 5, 0, 0, 0x84, 3]);
        report[40..43].copy_from_slice(&[75, 0, 45]);
        assert_eq!(
            parse_status(&report),
            Some([
                FanStatus {
                    rpm: 1500,
                    duty: 75
                },
                FanStatus { rpm: 0, duty: 0 },
                FanStatus { rpm: 900, duty: 45 },
            ])
        );
        assert!(parse_status(&report[..42]).is_none());
        report[0] = 0x21;
        assert!(parse_status(&report).is_none());
    }
}
