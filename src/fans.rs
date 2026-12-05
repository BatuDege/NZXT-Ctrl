use crate::lighting::REPORT_LEN;

pub const FAN_CHANNELS: u8 = 3;
pub const DUTY_REPORT_ID: u8 = 0x62;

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
