use serde::Deserialize;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::core::{PCSTR, w};

#[derive(Clone, Default)]
pub struct Hardware {
    pub cpu_temperature: Option<f64>,
    pub cpu_fan_rpm: Option<u32>,
    pub gpu_temperature: Option<f64>,
    pub gpu_mhz: Option<u32>,
    pub gpu_fan_rpm: Option<u32>,
    pub gpu_fan_percent: Option<u32>,
}

impl Hardware {
    pub(super) fn read(nvidia: Option<&Nvidia>) -> Self {
        let mut sensors = Sensors {
            nvidia_available: nvidia.is_some(),
            ..Sensors::default()
        };
        if let Some(tree) = sensor_tree() {
            tree.collect(&mut sensors);
        }
        let mut values = sensors.values;
        values.cpu_temperature = preferred_temperature(sensors.cpu_package, &sensors.cpu_cores);
        if values.cpu_temperature.is_none() || values.cpu_fan_rpm.is_none() {
            let (temperature, fan) = super::hwinfo::read();
            values.cpu_temperature = values.cpu_temperature.or(temperature);
            values.cpu_fan_rpm = values.cpu_fan_rpm.or(fan);
        }
        values.gpu_temperature = preferred_temperature(sensors.gpu_core, &sensors.gpu_other);
        if let Some(nvidia) = nvidia {
            nvidia.fill_missing(&mut values);
        }
        values
    }
}

pub fn cpu_fan_rank(name: &str) -> Option<u8> {
    let name = name.to_lowercase().replace(['_', '-'], " ");
    let words: Vec<_> = name.split_whitespace().collect();
    if words.iter().any(|word| word.contains("pump")) {
        return None;
    }
    match words.as_slice() {
        ["cpu"] => Some(1),
        words
            if words.contains(&"cpu")
                && words
                    .iter()
                    .any(|word| matches!(*word, "fan" | "lüfter" | "kühler")) =>
        {
            Some(0)
        }
        ["cpu", "opt"] => Some(2),
        _ => None,
    }
}

fn preferred_temperature(preferred: Option<f64>, others: &[f64]) -> Option<f64> {
    preferred
        .or_else(|| (!others.is_empty()).then(|| others.iter().sum::<f64>() / others.len() as f64))
}

#[derive(Default)]
struct Sensors {
    values: Hardware,
    nvidia_available: bool,
    gpu_id: Option<String>,
    cpu_package: Option<f64>,
    cpu_cores: Vec<f64>,
    gpu_core: Option<f64>,
    gpu_other: Vec<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Node {
    #[serde(default)]
    children: Vec<Node>,
    #[serde(default)]
    text: String,
    sensor_id: Option<String>,
    #[serde(rename = "Type", default)]
    kind: String,
    raw_value: Option<f64>,
    #[serde(default)]
    value: String,
}

impl Node {
    fn collect(&self, sensors: &mut Sensors) {
        if let Some(id) = self.sensor_id.as_deref() {
            let id = id.to_ascii_lowercase();
            let name = self.text.to_ascii_lowercase();
            let mut parts = id.trim_start_matches('/').split('/');
            let family = parts.next().unwrap_or_default();
            let cpu = family.ends_with("cpu");
            let gpu = family.starts_with("gpu")
                && parts.next().is_some_and(|index| {
                    if sensors.nvidia_available && (!family.contains("nvidia") || index != "0") {
                        return false;
                    }
                    let id = format!("{family}/{index}");
                    *sensors.gpu_id.get_or_insert_with(|| id.clone()) == id
                });
            let value = |suffix: &str| {
                self.raw_value.or_else(|| {
                    self.value
                        .trim()
                        .strip_suffix(suffix)?
                        .trim()
                        .replace(',', ".")
                        .parse()
                        .ok()
                })
            };
            match self.kind.as_str() {
                "Temperature" if cpu || gpu => {
                    if let Some(celsius) = value("°C").filter(|v| (-20.0..=125.0).contains(v)) {
                        if cpu
                            && (name.contains("package")
                                || name.contains("tctl")
                                || name == "cpu (t die)")
                            && !name.contains("distance")
                        {
                            sensors.cpu_package =
                                Some(sensors.cpu_package.map_or(celsius, |v| v.max(celsius)));
                        } else if cpu
                            && name.contains("core")
                            && !name.contains("max")
                            && !name.contains("average")
                            && !name.contains("distance")
                        {
                            sensors.cpu_cores.push(celsius);
                        } else if gpu && matches!(name.as_str(), "gpu core" | "gpu temperature") {
                            sensors.gpu_core =
                                Some(sensors.gpu_core.map_or(celsius, |v| v.max(celsius)));
                        } else if gpu {
                            sensors.gpu_other.push(celsius);
                        }
                    }
                }
                "Clock" if gpu && name == "gpu core" => {
                    sensors.values.gpu_mhz = value("MHz")
                        .filter(|v| (0.0..=10_000.0).contains(v))
                        .map(|v| v.round() as u32);
                }
                "Fan" => {
                    if let Some(rpm) = value("RPM")
                        .filter(|v| (0.0..=40_000.0).contains(v))
                        .map(|v| v.round() as u32)
                    {
                        if gpu {
                            let slot = &mut sensors.values.gpu_fan_rpm;
                            *slot = Some(slot.map_or(rpm, |v| v.max(rpm)));
                        } else if cpu_fan_rank(&name).is_some() {
                            let slot = &mut sensors.values.cpu_fan_rpm;
                            *slot = Some(slot.map_or(rpm, |v| v.max(rpm)));
                        }
                    }
                }
                _ => {}
            }
        }
        for child in &self.children {
            child.collect(sensors);
        }
    }
}

fn sensor_tree() -> Option<Node> {
    let exe = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/curl.exe");
    let output = Command::new(exe)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-q",
            "--fail",
            "--silent",
            "--noproxy",
            "*",
            "--max-time",
            "2",
            "--max-filesize",
            "4194304",
            "http://127.0.0.1:8085/data.json",
        ])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| serde_json::from_slice(&output.stdout).ok())
        .flatten()
}

type ManagerCall = unsafe extern "C" fn() -> i32;
type GetDevice = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type GetReading = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type GetFan = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;

pub(super) struct Nvidia {
    library: HMODULE,
    shutdown: Option<ManagerCall>,
    device: *mut c_void,
    temperature: Option<GetReading>,
    clock: Option<GetReading>,
    fan: Option<GetFan>,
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
            fan: None,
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
            nv.fan = load(c"nvmlDeviceGetFanSpeed".as_ptr().cast())
                .map(|f| std::mem::transmute::<_, GetFan>(f));
        }
        Some(nv)
    }

    fn fill_missing(&self, values: &mut Hardware) {
        let read = |f: GetReading| {
            let mut value = 0;
            (unsafe { f(self.device, 0, &mut value) } == 0).then_some(value)
        };
        values.gpu_temperature = values
            .gpu_temperature
            .or_else(|| self.temperature.and_then(read).map(f64::from));
        values.gpu_mhz = values.gpu_mhz.or_else(|| self.clock.and_then(read));
        if values.gpu_fan_rpm.is_none()
            && let Some(fan) = self.fan
        {
            let mut value = 0;
            values.gpu_fan_percent =
                (unsafe { fan(self.device, &mut value) } == 0).then_some(value);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_package_temperature_and_keeps_fan_sources_distinct() {
        let json = r#"{"Children":[
            {"Text":"CPU Package","SensorId":"/intelcpu/0/temperature/0","Type":"Temperature","RawValue":55},
            {"Text":"CPU Package Distance to TjMax","SensorId":"/intelcpu/0/temperature/1","Type":"Temperature","RawValue":90},
            {"Text":"CPU Core #1","SensorId":"/intelcpu/0/temperature/2","Type":"Temperature","RawValue":42},
            {"Text":"CPU Core #2","SensorId":"/intelcpu/0/temperature/3","Type":"Temperature","RawValue":46},
            {"Text":"CPU Fan","SensorId":"/lpc/0/fan/0","Type":"Fan","Value":"910 RPM"},
            {"Text":"Fan #2","SensorId":"/lpc/0/fan/1","Type":"Fan","RawValue":2400},
            {"Text":"GPU Fan","SensorId":"/gpu-nvidia/0/fan/0","Type":"Fan","RawValue":1300}
        ]}"#;
        let tree: Node = serde_json::from_str(json).unwrap();
        let mut sensors = Sensors::default();
        tree.collect(&mut sensors);

        assert_eq!(
            preferred_temperature(sensors.cpu_package, &sensors.cpu_cores),
            Some(55.0)
        );
        assert_eq!(preferred_temperature(None, &sensors.cpu_cores), Some(44.0));
        assert_eq!(sensors.values.cpu_fan_rpm, Some(910));
        assert_eq!(sensors.values.gpu_fan_rpm, Some(1300));
    }
}
