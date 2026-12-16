use crate::hid::{read_matching_report, write_report};
use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::time::Duration;
use windows_sys::Win32::Devices::HumanInterfaceDevice::{HIDP_CAPS, HidD_FlushQueue};

const CHARGING_FLAG: u8 = 0x01;
const RESPONSE_TIMEOUT: Duration = Duration::from_millis(750);

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct BatteryStatus {
    pub percentage: u16,
    pub voltage_mv: u16,
    pub charging: bool,
}

fn parse_report(data: &[u8]) -> Result<Option<BatteryStatus>, &'static str> {
    if data.len() < 23 || !data.starts_with(&[0x4E, 0x02, 0x97]) {
        return Ok(None);
    }

    let percentage = u16::from_le_bytes([data[17], data[18]]);
    if percentage > 100 {
        return Err("Ungültiger Akkustand");
    }

    Ok(Some(BatteryStatus {
        percentage,
        voltage_mv: u16::from_be_bytes([data[8], data[9]]),
        charging: data[22] & CHARGING_FLAG != 0,
    }))
}

pub fn read_battery(handle: &OwnedHandle, caps: &HIDP_CAPS) -> io::Result<BatteryStatus> {
    unsafe { HidD_FlushQueue(handle.as_raw_handle()) };
    let mut request = [0; 65];
    let length = usize::from(caps.OutputReportByteLength);
    let start = length - 64;
    request[start..start + 5].copy_from_slice(&[0x4e, 0x02, 0x81, 0, 0xb0]);
    write_report(handle, &request[..length])?;

    if caps.InputReportByteLength == 64 {
        read_matching_report::<64, _>(handle, RESPONSE_TIMEOUT, |report| {
            parse_report(report).ok().flatten()
        })
    } else {
        read_matching_report::<65, _>(handle, RESPONSE_TIMEOUT, |report| {
            parse_report(report.strip_prefix(&[0]).unwrap_or(report))
                .ok()
                .flatten()
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_telemetry_with_mixed_byte_order_and_charging_flag() {
        let mut report = [0; 23];
        report[..3].copy_from_slice(&[0x4E, 0x02, 0x97]);
        report[8..10].copy_from_slice(&3800u16.to_be_bytes());
        report[17..19].copy_from_slice(&42u16.to_le_bytes());
        report[22] = 0b101;

        let status = parse_report(&report).unwrap().unwrap();
        assert_eq!(status.percentage, 42);
        assert_eq!(status.voltage_mv, 3800);
        assert!(status.charging);

        report[17] = 0;
        report[22] = 0b100;
        let empty = parse_report(&report).unwrap().unwrap();
        assert_eq!(empty.percentage, 0);
        assert!(!empty.charging);

        report[18] = 1;
        assert!(parse_report(&report).is_err());
    }

    #[test]
    fn ignores_short_reports_and_acknowledgements() {
        let mut report = [0; 23];
        report[..3].copy_from_slice(&[0x4E, 0x02, 0x97]);
        assert!(parse_report(&report[..22]).unwrap().is_none());
        report[1] = 0xE5;
        assert!(parse_report(&report).unwrap().is_none());
    }
}
