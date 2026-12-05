use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::core::{PCSTR, w};

#[derive(Clone, Default)]
pub struct Hardware {
    pub cpu_temperature: Option<f64>,
    pub cpu_watts: Option<f64>,
    pub gpu_temperature: Option<f64>,
    pub gpu_mhz: Option<u32>,
    pub gpu_watts: Option<f64>,
}
type ManagerCall = unsafe extern "C" fn() -> i32;
type GetDevice = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type GetReading = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type GetPower = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;

pub(super) struct Nvidia {
    library: HMODULE,
    shutdown: Option<ManagerCall>,
    device: *mut c_void,
    temperature: Option<GetReading>,
    clock: Option<GetReading>,
    power: Option<GetPower>,
}

impl Nvidia {
    pub fn open() -> Option<Self> {
        // The driver installs NVML in System32. Avoid searching the working directory.
        let library =
            unsafe { LoadLibraryExW(w!("nvml.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if library.is_null() {
            return None;
        }
        let mut nv = Self {
            library,
            shutdown: None,
            device: null_mut(),
            temperature: None,
            clock: None,
            power: None,
        };
        let load = |name: PCSTR| unsafe { GetProcAddress(library, name) };
        unsafe {
            let init: ManagerCall = std::mem::transmute(load(c"nvmlInit_v2".as_ptr().cast())?);
            let shutdown: ManagerCall = std::mem::transmute(load(c"nvmlShutdown".as_ptr().cast())?);
            if init() != 0 {
                return None;
            }
            nv.shutdown = Some(shutdown);
            let get_device: GetDevice =
                std::mem::transmute(load(c"nvmlDeviceGetHandleByIndex_v2".as_ptr().cast())?);
            if get_device(0, &mut nv.device) != 0 || nv.device.is_null() {
                return None;
            }
            nv.temperature = load(c"nvmlDeviceGetTemperature".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, GetReading>(f));
            nv.clock = load(c"nvmlDeviceGetClockInfo".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, GetReading>(f));
            nv.power = load(c"nvmlDeviceGetPowerUsage".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, GetPower>(f));
        }
        Some(nv)
    }

    pub fn read(&self, values: &mut Hardware) {
        let read = |f: GetReading| {
            let mut value = 0;
            (unsafe { f(self.device, 0, &mut value) } == 0).then_some(value)
        };
        values.gpu_temperature = self.temperature.and_then(read).map(f64::from);
        values.gpu_mhz = self.clock.and_then(read);
        if let Some(power) = self.power {
            let mut milliwatts = 0;
            if unsafe { power(self.device, &mut milliwatts) } == 0 {
                values.gpu_watts = Some(f64::from(milliwatts) / 1000.0);
            }
        }
    }
}
impl Drop for Nvidia {
    fn drop(&mut self) {
        unsafe {
            if let Some(shutdown) = self.shutdown {
                shutdown();
            }
            FreeLibrary(self.library);
        }
    }
}
