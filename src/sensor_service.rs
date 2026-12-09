#[path = "system_info/pawnio.rs"]
mod pawnio;

use pawnio::CpuSensors;
use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_GEN_FAILURE, ERROR_SERVICE_DOES_NOT_EXIST,
    GetLastError, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
};
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::core::w;

const SERVICE: windows_sys::core::PCWSTR = w!("NZXTCtrlSensors");
const MAPPING: windows_sys::core::PCWSTR = w!(r"Global\NZXTCtrlCpuSensorsV1");
const MISSING: u16 = u16::MAX;
static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct CpuReading {
    pub temperature: Option<f64>,
    pub watts: Option<f64>,
    pub note: Option<&'static str>,
}

pub fn supports_cpu_temperature() -> bool {
    pawnio::intel_package_thermal() == Some(true)
}

pub fn pawnio_missing() -> bool {
    unsafe {
        let manager = OpenSCManagerW(null_mut(), null_mut(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return false;
        }
        let driver = OpenServiceW(manager, w!("PawnIO"), SERVICE_QUERY_STATUS);
        let missing = driver.is_null() && GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST;
        if !driver.is_null() {
            CloseServiceHandle(driver);
        }
        CloseServiceHandle(manager);
        missing
    }
}

pub fn read_cpu() -> CpuReading {
    let value = unsafe {
        let handle = OpenFileMappingW(FILE_MAP_READ, 0, MAPPING);
        if handle.is_null() {
            return unavailable("Dienst fehlt");
        }
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, size_of::<AtomicU64>());
        CloseHandle(handle);
        if view.Value.is_null() {
            return unavailable("Dienstfehler");
        }
        let value = (&*view.Value.cast::<AtomicU64>()).load(Ordering::Acquire);
        UnmapViewOfFile(view);
        value
    };
    unpack(value, uptime_seconds()).unwrap_or_else(|| unavailable("Dienst wartet"))
}

fn unavailable(note: &'static str) -> CpuReading {
    CpuReading {
        note: Some(note),
        ..CpuReading::default()
    }
}

pub fn dispatch() -> i32 {
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: SERVICE.cast_mut(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return io::Error::last_os_error().raw_os_error().unwrap_or(1);
    }
    0
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let status = unsafe { RegisterServiceCtrlHandlerW(SERVICE, Some(control)) };
    if status.is_null() {
        return;
    }
    set_status(status, SERVICE_START_PENDING, 0);
    let Ok(mapping) = WritableMapping::create() else {
        set_status(status, SERVICE_STOPPED, ERROR_GEN_FAILURE);
        return;
    };
    set_status(status, SERVICE_RUNNING, 0);
    let mut sensor = CpuSensors::open();
    while !STOP.load(Ordering::Relaxed) {
        let value = match &mut sensor {
            Ok(sensor) => pack(
                uptime_seconds(),
                sensor.temperature(),
                sensor.package_watts(),
            ),
            Err(error) => {
                let value = pack_error(uptime_seconds(), error);
                sensor = CpuSensors::open();
                value
            }
        };
        mapping.publish(value);
        std::thread::sleep(Duration::from_secs(2));
    }
    set_status(status, SERVICE_STOP_PENDING, 0);
    drop(mapping);
    set_status(status, SERVICE_STOPPED, 0);
}

unsafe extern "system" fn control(code: u32) {
    if matches!(code, SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN) {
        STOP.store(true, Ordering::Relaxed);
    }
}

fn set_status(handle: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE, error: u32) {
    let pending = matches!(state, SERVICE_START_PENDING | SERVICE_STOP_PENDING);
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: error,
        dwCheckPoint: u32::from(pending),
        dwWaitHint: if pending { 3000 } else { 0 },
        ..SERVICE_STATUS::default()
    };
    unsafe { SetServiceStatus(handle, &status) };
}

struct WritableMapping {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    handle: windows_sys::Win32::Foundation::HANDLE,
}

impl WritableMapping {
    fn create() -> io::Result<Self> {
        // SYSTEM owns the mapping. Interactive users receive FILE_MAP_READ only.
        let mut descriptor = null_mut();
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;GA;;;SY)(A;;0x4;;;IU)"),
                1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                &attributes,
                PAGE_READWRITE,
                0,
                size_of::<AtomicU64>() as u32,
                MAPPING,
            );
            let error = GetLastError();
            LocalFree(descriptor);
            if handle.is_null() {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            if error == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            let view = MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, size_of::<AtomicU64>());
            if view.Value.is_null() {
                let error = io::Error::last_os_error();
                CloseHandle(handle);
                return Err(error);
            }
            // Keep the handle open so other processes can find the mapping by name.
            Ok(Self { view, handle })
        }
    }

    fn publish(&self, value: u64) {
        unsafe { &*self.view.Value.cast::<AtomicU64>() }.store(value, Ordering::Release);
    }
}

impl Drop for WritableMapping {
    fn drop(&mut self) {
        self.publish(0);
        unsafe {
            UnmapViewOfFile(self.view);
            CloseHandle(self.handle);
        }
    }
}

fn uptime_seconds() -> u32 {
    (unsafe { GetTickCount64() } / 1000) as u32
}

// One atomic word prevents the reader from combining values from two samples.
// High 32 bits hold boot-relative seconds, lows hold tenths of degrees and watts.
fn pack(tick: u32, temperature: Option<f64>, watts: Option<f64>) -> u64 {
    let encode = |value: Option<f64>| value.map_or(MISSING, |v| (v * 10.0).round() as u16);
    (u64::from(tick) << 32) | (u64::from(encode(temperature)) << 16) | u64::from(encode(watts))
}

fn pack_error(tick: u32, error: &str) -> u64 {
    let code = match error {
        "PawnIO fehlt" => 0xff01,
        "Nur Intel" => 0xff02,
        _ => 0xff03,
    };
    (u64::from(tick) << 32) | (u64::from(MISSING) << 16) | code
}

fn unpack(value: u64, now: u32) -> Option<CpuReading> {
    let tick = (value >> 32) as u32;
    if value == 0 || now.wrapping_sub(tick) > 8 {
        return None;
    }
    let temperature = (value >> 16) as u16;
    let watts = value as u16;
    if temperature == MISSING {
        match watts {
            0xff01 => return Some(unavailable("PawnIO fehlt")),
            0xff02 => return Some(unavailable("Nur Intel")),
            0xff03 => return Some(unavailable("PawnIO-Fehler")),
            _ => {}
        }
    }
    Some(CpuReading {
        temperature: (temperature <= 1250).then(|| f64::from(temperature) / 10.0),
        watts: (watts <= 20_000).then(|| f64::from(watts) / 10.0),
        note: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_fresh_readings_without_confusing_low_power_with_errors() {
        let both = unpack(pack(100, Some(52.4), Some(18.9)), 102).unwrap();
        assert_eq!((both.temperature, both.watts), (Some(52.4), Some(18.9)));
        let watts_only = unpack(pack(100, None, Some(0.2)), 101).unwrap();
        assert_eq!((watts_only.watts, watts_only.note), (Some(0.2), None));
        assert_eq!(
            unpack(pack_error(100, "PawnIO fehlt"), 100).unwrap().note,
            Some("PawnIO fehlt")
        );
        assert!(unpack(pack(100, Some(50.0), None), 109).is_none());
        assert!(unpack(0, 0).is_none());
    }
}
