use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ, GENERIC_WRITE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::w;

const INTEL_MODULE: &[u8] = include_bytes!("../../assets/pawnio/IntelMSR.bin");
const PAWNIO_DEVICE_TYPE: u32 = 41394 << 16;
const LOAD_BINARY: u32 = PAWNIO_DEVICE_TYPE | (0x821 << 2);
const EXECUTE_FUNCTION: u32 = PAWNIO_DEVICE_TYPE | (0x841 << 2);

enum IntelMsr {
    TemperatureTarget = 0x1a2,
    PackageThermalStatus = 0x1b1,
    RaplUnits = 0x606,
    PackageEnergy = 0x611,
}

pub(super) struct CpuSensors {
    driver: OwnedHandle,
    temperature_target: Option<u64>,
    joules_per_tick: Option<f64>,
    previous_energy: Option<(u32, Instant)>,
}

impl CpuSensors {
    pub fn open() -> Result<Self, &'static str> {
        let package_thermal = intel_package_thermal().ok_or("Nur Intel")?;
        let raw = unsafe {
            CreateFileW(
                w!(r"\\?\GLOBALROOT\Device\PawnIO"),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            let code = io::Error::last_os_error()
                .raw_os_error()
                .map(|code| code as u32);
            return Err(match code {
                Some(ERROR_ACCESS_DENIED) => "Admin nötig",
                Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => "PawnIO fehlt",
                _ => "PawnIO-Fehler",
            });
        }
        let driver = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut returned = 0;
        if unsafe {
            DeviceIoControl(
                driver.as_raw_handle(),
                LOAD_BINARY,
                INTEL_MODULE.as_ptr().cast(),
                INTEL_MODULE.len() as u32,
                null_mut(),
                0,
                &mut returned,
                null_mut(),
            )
        } == 0
        {
            return Err("Modulfehler");
        }
        let mut sensor = Self {
            driver,
            temperature_target: None,
            joules_per_tick: None,
            previous_energy: None,
        };
        if package_thermal {
            sensor.temperature_target = sensor.read_msr(IntelMsr::TemperatureTarget);
        }
        sensor.joules_per_tick = sensor
            .read_msr(IntelMsr::RaplUnits)
            .map(|units| 2f64.powi(-(((units >> 8) & 0x1f) as i32)));
        Ok(sensor)
    }

    fn read_msr(&self, msr: IntelMsr) -> Option<u64> {
        let mut input = [0u8; 40];
        let operation = b"ioctl_read_msr";
        input[..operation.len()].copy_from_slice(operation);
        input[32..].copy_from_slice(&(msr as u64).to_le_bytes());
        let mut value = 0u64;
        let mut returned = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.driver.as_raw_handle(),
                EXECUTE_FUNCTION,
                input.as_ptr().cast(),
                input.len() as u32,
                std::ptr::from_mut(&mut value).cast(),
                size_of_val(&value) as u32,
                &mut returned,
                null_mut(),
            )
        };
        (ok != 0 && returned as usize == size_of_val(&value)).then_some(value)
    }

    pub fn temperature(&self) -> Option<f64> {
        let maximum = ((self.temperature_target? >> 16) & 0xff) as i32;
        let distance = ((self.read_msr(IntelMsr::PackageThermalStatus)? >> 16) & 0x7f) as i32;
        let celsius = maximum - distance;
        (maximum > 0 && (0..=125).contains(&celsius)).then_some(f64::from(celsius))
    }

    pub fn package_watts(&mut self) -> Option<f64> {
        let unit = self.joules_per_tick?;
        let energy = self.read_msr(IntelMsr::PackageEnergy);
        let sample = energy.map(|raw| (raw as u32, Instant::now()));
        let previous = std::mem::replace(&mut self.previous_energy, sample);
        let (current, now) = sample?;
        let (previous, then) = previous?;
        power_between(previous, current, unit, now - then)
    }
}

pub(super) fn intel_package_thermal() -> Option<bool> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let vendor = __cpuid(0);
        if (vendor.ebx, vendor.edx, vendor.ecx) != (0x756e6547, 0x49656e69, 0x6c65746e) {
            return None;
        }
        Some(vendor.eax >= 6 && __cpuid(6).eax & (1 << 6) != 0)
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

fn power_between(before: u32, after: u32, unit: f64, elapsed: Duration) -> Option<f64> {
    if elapsed.is_zero() || elapsed > Duration::from_secs(15) {
        return None;
    }
    // Intel's package energy counter is 32 bits and wraps at its maximum.
    let watts = f64::from(after.wrapping_sub(before)) * unit / elapsed.as_secs_f64();
    (0.0..=2000.0).contains(&watts).then_some(watts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_rapl_wrap_and_discards_old_samples() {
        assert_eq!(
            power_between(u32::MAX - 15, 16, 0.5, Duration::from_secs(2)),
            Some(8.0)
        );
        assert_eq!(power_between(90, 80, 0.5, Duration::from_secs(2)), None);
        assert_eq!(power_between(0, 100, 0.5, Duration::from_secs(30)), None);
    }
}
