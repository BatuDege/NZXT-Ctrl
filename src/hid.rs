use crate::fans::{DUTY_REPORT_ID, FAN_CHANNELS, FanStatus, duty_report, parse_status};
use crate::lighting::{COLOR_REPORT_ID, Color, REPORT_LEN, fixed_color_report};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidD_FlushQueue,
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetHidGuid, HidD_GetPreparsedData,
    HidD_GetSerialNumberString, HidP_GetCaps, HidP_GetValueCaps, HidP_Output,
};
use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Threading::CreateEventW;
use windows_sys::core::GUID;

#[derive(Clone)]
pub struct Controller {
    path: Vec<u16>,
    pub id: String,
    pub product_id: u16,
    pub name: &'static str,
    pub channels: u8,
}

impl Controller {
    pub fn fan_channels(&self) -> u8 {
        if self.product_id == 0x2020 {
            FAN_CHANNELS
        } else {
            0
        }
    }

    pub fn set_fan_duty(&self, channel: u8, duty: u8) -> io::Result<()> {
        let report = duty_report(channel, duty).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Ungültiger Lüfterkanal oder Prozentwert.",
            )
        })?;
        let handle = self.open_fans(GENERIC_WRITE)?;
        write_report(&handle, &report)
    }

    pub fn fan_status(&self) -> io::Result<[FanStatus; FAN_CHANNELS as usize]> {
        let handle = self.open_fans(GENERIC_READ | GENERIC_WRITE)?;
        // Request periodic status without re-detecting fans, which resets their duty values.
        write_command(&handle, &[0x60, 2, 1, 0xe8, 1, 1, 0xe8, 1])?;
        read_matching_report::<REPORT_LEN, _>(&handle, Duration::from_millis(1500), parse_status)
    }

    fn open_fans(&self, access: u32) -> io::Result<OwnedHandle> {
        if self.fan_channels() == 0 {
            return Err(io::Error::other(
                "Dieser Controller hat keine Lüfterkanäle.",
            ));
        }
        let handle = open_path(&self.path, access)?;
        check_output_report(&handle, DUTY_REPORT_ID)?;
        Ok(handle)
    }

    pub fn set_colors(&self, channels: &[(u8, Color)]) -> io::Result<()> {
        if channels.is_empty() {
            return Ok(());
        }
        if channels
            .iter()
            .any(|(channel, _)| !(1..=self.channels).contains(channel))
        {
            return Err(io::Error::other("Ungültiger RGB-Kanal."));
        }
        let handle = self.open(GENERIC_WRITE)?;
        for &(channel, color) in channels {
            write_report(&handle, &fixed_color_report(channel, color))
                .map_err(|error| io::Error::other(format!("RGB {channel} – {error}")))?;
        }
        Ok(())
    }

    pub fn accessories(&self) -> io::Result<Vec<Vec<u8>>> {
        let handle = self.open(GENERIC_READ | GENERIC_WRITE)?;
        // Ask for the accessory list without changing lighting or cooling settings.
        write_command(&handle, &[0x20, 0x03])?;
        // The fan controller can interleave periodic fan reports with its RGB reply.
        let timeout = if self.fan_channels() > 0 { 1000 } else { 450 };
        read_matching_report::<REPORT_LEN, _>(&handle, Duration::from_millis(timeout), |report| {
            parse_accessories(report, self.channels)
        })
    }

    fn open(&self, access: u32) -> io::Result<OwnedHandle> {
        let handle = open_path(&self.path, access)?;
        check_output_report(&handle, COLOR_REPORT_ID)?;
        Ok(handle)
    }
}

fn write_command(handle: &OwnedHandle, command: &[u8]) -> io::Result<()> {
    let mut report = [0; REPORT_LEN];
    report[..command.len()].copy_from_slice(command);
    write_report(handle, &report)
}

fn read_matching_report<const N: usize, T>(
    handle: &OwnedHandle,
    timeout: Duration,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> io::Result<T> {
    let deadline = Instant::now() + timeout;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let mut report = [0; N];
        let count = transfer(
            handle,
            remaining.as_millis().max(1) as u32,
            |handle, operation| unsafe {
                ReadFile(handle, report.as_mut_ptr(), N as u32, null_mut(), operation)
            },
        )?;
        if let Some(value) = parse(&report[..count]) {
            return Ok(value);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Keine passende Antwort vom Controller.",
    ))
}

fn parse_accessories(report: &[u8], channels: u8) -> Option<Vec<Vec<u8>>> {
    if !report.starts_with(&[0x21, 0x03]) || report.get(14)? != &channels {
        return None;
    }
    let ids = report.get(15..15 + 6 * usize::from(channels))?;
    Some(
        ids.as_chunks::<6>()
            .0
            .iter()
            .map(|port| port.iter().copied().take_while(|id| *id != 0).collect())
            .collect(),
    )
}

pub fn controllers() -> io::Result<Vec<Controller>> {
    let interfaces = hid_interfaces()?;
    let mut controllers = Vec::new();
    for path in interfaces
        .split(|unit| *unit == 0)
        .take_while(|path| !path.is_empty())
    {
        let path: Vec<_> = path.iter().copied().chain([0]).collect();
        let Ok(handle) = open_path(&path, 0) else {
            continue;
        };
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        if !unsafe { HidD_GetAttributes(handle.as_raw_handle(), &mut attributes) }
            || attributes.VendorID != 0x1e71
        {
            continue;
        }
        let (name, channels) = match attributes.ProductID {
            0x2020 => ("NZXT RGB & Fan Controller V2", 6),
            0x2012 | 0x2021 => ("NZXT RGB Controller", 3),
            _ => continue,
        };
        if check_output_report(&handle, COLOR_REPORT_ID).is_ok() {
            let mut serial = [0u16; 128];
            let serial_len = unsafe {
                HidD_GetSerialNumberString(
                    handle.as_raw_handle(),
                    serial.as_mut_ptr().cast(),
                    size_of_val(&serial) as u32,
                )
            }
            .then(|| serial.iter().position(|&unit| unit == 0))
            .flatten();
            let identity = match serial_len {
                Some(len @ 1..) => String::from_utf16_lossy(&serial[..len]),
                _ => String::from_utf16_lossy(&path[..path.len() - 1]),
            };
            controllers.push(Controller {
                path,
                id: format!("{:04x}:{}", attributes.ProductID, identity.to_lowercase()),
                product_id: attributes.ProductID,
                name,
                channels,
            });
        }
    }
    controllers.sort_by(|left, right| {
        right
            .channels
            .cmp(&left.channels)
            .then(left.product_id.cmp(&right.product_id))
            .then(left.id.cmp(&right.id))
    });
    Ok(controllers)
}

#[derive(Clone, Copy)]
pub struct MouseBattery {
    pub percent: u8,
    pub charging: bool,
}

pub fn lift_elite_battery() -> Option<MouseBattery> {
    let interfaces = hid_interfaces().ok()?;
    let mut collections = Vec::new();
    for path in interfaces.split_inclusive(|&unit| unit == 0) {
        if path.len() <= 1 {
            break;
        }
        let Ok(handle) = open_path(path, 0) else {
            continue;
        };
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        if !unsafe { HidD_GetAttributes(handle.as_raw_handle(), &mut attributes) }
            || attributes.VendorID != 0x1e71
            || !matches!(attributes.ProductID, 0x2101 | 0x2129)
        {
            continue;
        }
        let mut data = Default::default();
        if !unsafe { HidD_GetPreparsedData(handle.as_raw_handle(), &mut data) } {
            continue;
        }
        let mut caps = HIDP_CAPS::default();
        let status = unsafe { HidP_GetCaps(data, &mut caps) };
        unsafe { HidD_FreePreparsedData(data) };
        if status != HIDP_STATUS_SUCCESS
            || (caps.UsagePage, caps.Usage) != (0xffca, 1)
            || !matches!(caps.InputReportByteLength, 64 | 65)
            || !matches!(caps.OutputReportByteLength, 64 | 65)
        {
            continue;
        }

        collections.push((attributes.ProductID, path, caps));
    }
    // Prefer the cable when the receiver is also connected.
    collections.sort_by_key(|(pid, _, _)| std::cmp::Reverse(*pid));
    collections.into_iter().find_map(|(_, path, caps)| {
        let handle = open_path(path, GENERIC_READ | GENERIC_WRITE).ok()?;
        unsafe { HidD_FlushQueue(handle.as_raw_handle()) };
        // A 65-byte unnumbered collection prepends the Windows report ID 0.
        let mut request = [0; 65];
        let length = usize::from(caps.OutputReportByteLength);
        let start = length - 64;
        request[start..start + 5].copy_from_slice(&[0x4e, 0x02, 0x81, 0, 0xb0]);
        write_report(&handle, &request[..length]).ok()?;
        let timeout = Duration::from_millis(750);
        if caps.InputReportByteLength == 64 {
            read_matching_report::<64, _>(&handle, timeout, parse_mouse_battery).ok()
        } else {
            read_matching_report::<65, _>(&handle, timeout, |report| {
                parse_mouse_battery(report.strip_prefix(&[0]).unwrap_or(report))
            })
            .ok()
        }
    })
}

fn parse_mouse_battery(report: &[u8]) -> Option<MouseBattery> {
    if report.len() < 27 || !report.starts_with(&[0x4e, 0x02, 0x97]) {
        return None;
    }
    let percent = u16::from_le_bytes([report[17], report[18]]);
    (percent <= 100).then_some(MouseBattery {
        percent: percent as u8,
        charging: report[22] & 1 != 0,
    })
}

fn hid_interfaces() -> io::Result<Vec<u16>> {
    let mut guid = GUID::default();
    unsafe { HidD_GetHidGuid(&mut guid) };
    // The device list can grow between the size query and the read.
    for _ in 0..3 {
        let mut length = 0;
        let result = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut length,
                &guid,
                null(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if result != CR_SUCCESS {
            return Err(io::Error::other(format!(
                "HID-Liste konnte nicht gelesen werden ({result:#x})."
            )));
        }
        let mut interfaces = vec![0; length as usize];
        let result = unsafe {
            CM_Get_Device_Interface_ListW(
                &guid,
                null(),
                interfaces.as_mut_ptr(),
                length,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        match result {
            CR_SUCCESS => return Ok(interfaces),
            CR_BUFFER_SMALL => continue,
            _ => {
                return Err(io::Error::other(format!(
                    "HID-Liste konnte nicht gelesen werden ({result:#x})."
                )));
            }
        }
    }
    Err(io::Error::other(
        "Die HID-Geräteliste hat sich während der Suche geändert.",
    ))
}

fn open_path(path: &[u16], access: u32) -> io::Result<OwnedHandle> {
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn check_output_report(handle: &OwnedHandle, report_id: u8) -> io::Result<()> {
    let mut data = Default::default();
    if !unsafe { HidD_GetPreparsedData(handle.as_raw_handle(), &mut data) } {
        return Err(io::Error::last_os_error());
    }
    let supported = unsafe {
        let mut caps = HIDP_CAPS::default();
        let supported = HidP_GetCaps(data, &mut caps) == HIDP_STATUS_SUCCESS
            && caps.UsagePage == 0xff00
            && caps.OutputReportByteLength as usize == REPORT_LEN;
        let has_report = supported && {
            let mut count = caps.NumberOutputValueCaps;
            let mut values = vec![HIDP_VALUE_CAPS::default(); usize::from(count)];
            HidP_GetValueCaps(HidP_Output, values.as_mut_ptr(), &mut count, data)
                == HIDP_STATUS_SUCCESS
                && values
                    .iter()
                    .take(usize::from(count))
                    .any(|value| value.ReportID == report_id)
        };
        HidD_FreePreparsedData(data);
        has_report
    };
    if supported {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Das Gerät unterstützt den HID-Ausgabebericht 0x{report_id:02X} nicht."
        )))
    }
}

fn write_report(handle: &OwnedHandle, report: &[u8]) -> io::Result<()> {
    let written = transfer(handle, 500, |handle, operation| unsafe {
        WriteFile(
            handle,
            report.as_ptr(),
            report.len() as u32,
            null_mut(),
            operation,
        )
    })?;
    if written != report.len() {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "USB-Bericht unvollständig gesendet.",
        ));
    }
    Ok(())
}

fn transfer(
    handle: &OwnedHandle,
    timeout_ms: u32,
    start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
) -> io::Result<usize> {
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut operation = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    let handle = handle.as_raw_handle();
    let mut written = 0;
    // Keep the report, event and OVERLAPPED alive until the operation completes.
    unsafe {
        if start(handle, &mut operation) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        if GetOverlappedResultEx(handle, &operation, &mut written, timeout_ms, 0) == 0 {
            let error = io::Error::last_os_error();
            CancelIoEx(handle, &operation);
            GetOverlappedResult(handle, &operation, &mut written, 1);
            return Err(error);
        }
    }
    Ok(written as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "benötigt eine eingeschaltete NZXT Lift Elite Wireless"]
    fn reads_live_lift_elite_battery() {
        let battery = lift_elite_battery().expect("Keine Akkuantwort der Lift Elite Wireless");
        eprintln!("{} %, lädt: {}", battery.percent, battery.charging);
    }

    #[test]
    #[ignore = "benötigt den RGB & Fan Controller V2 am USB-Bus"]
    fn reads_live_fan_status() {
        let controllers = controllers().unwrap();
        let controller = controllers
            .iter()
            .find(|device| device.fan_channels() > 0)
            .expect("NZXT RGB & Fan Controller V2 fehlt");
        let status = controller.fan_status().unwrap();
        eprintln!("{status:?}");
        assert!(status.iter().all(|fan| fan.duty <= 100));
    }

    #[test]
    #[ignore = "benötigt beide NZXT-Controller am USB-Bus"]
    fn detects_both_controllers() {
        let controllers = controllers().unwrap();
        for (product_id, channels) in [(0x2012, 3), (0x2020, 6)] {
            let controller = controllers
                .iter()
                .find(|device| device.product_id == product_id)
                .unwrap_or_else(|| panic!("Controller 1E71:{product_id:04X} fehlt"));
            assert_eq!(controller.channels, channels);
        }
    }

    #[test]
    #[ignore = "benötigt beide Controller und freien HID-Zugriff"]
    fn sends_firmware_query_to_both_controllers() {
        let controllers = controllers().unwrap();
        for product_id in [0x2012, 0x2020] {
            let controller = controllers
                .iter()
                .find(|device| device.product_id == product_id)
                .unwrap_or_else(|| panic!("Controller 1E71:{product_id:04X} fehlt"));
            let handle = controller
                .open(GENERIC_WRITE)
                .unwrap_or_else(|error| panic!("Controller 1E71:{product_id:04X} – {error}"));
            let mut firmware_request = [0; REPORT_LEN];
            firmware_request[..2].copy_from_slice(&[0x10, 0x01]);
            write_report(&handle, &firmware_request).unwrap();
        }
    }
}
#[test]
fn parses_occupied_and_empty_rgb_ports() {
    let mut report = [0; REPORT_LEN];
    report[..2].copy_from_slice(&[0x21, 3]);
    report[14] = 3;
    report[15] = 0x17;
    report[21..24].copy_from_slice(&[4, 4, 4]);
    assert_eq!(
        parse_accessories(&report, 3),
        Some(vec![vec![0x17], vec![4, 4, 4], vec![]])
    );
    assert_eq!(parse_accessories(&report[..25], 3), None);
}
