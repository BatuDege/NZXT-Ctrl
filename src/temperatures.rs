use serde::Deserialize;
use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub type Temperatures = BTreeMap<String, (String, Option<f64>)>;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Node {
    text: String,
    #[serde(default)]
    children: Vec<Node>,
    #[serde(default)]
    hardware_id: Option<String>,
    #[serde(default)]
    sensor_id: Option<String>,
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(default)]
    raw_value: Option<f64>,
    #[serde(default)]
    value: String,
}

pub fn read() -> Temperatures {
    let Some(root) = std::env::var_os("SystemRoot") else {
        return Temperatures::new();
    };
    let output = Command::new(PathBuf::from(root).join("System32").join("curl.exe"))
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
        .output();
    let mut temperatures = Temperatures::new();
    if let Ok(output) = output
        && output.status.success()
        && let Ok(node) = serde_json::from_slice::<Node>(&output.stdout)
    {
        node.collect("", &mut temperatures);
    }
    temperatures
}

impl Node {
    fn collect(self, hardware: &str, temperatures: &mut Temperatures) {
        let hardware = if self.hardware_id.is_some() {
            &self.text
        } else {
            hardware
        };
        if self.kind == "Temperature"
            && let Some(id) = self.sensor_id
        {
            let value = self
                .raw_value
                .or_else(|| {
                    self.value
                        .trim()
                        .strip_suffix("°C")?
                        .trim()
                        .replace(',', ".")
                        .parse()
                        .ok()
                })
                .filter(|v| (-20.0..=125.0).contains(v));
            let name = if hardware.is_empty() {
                format!("{} · {id}", self.text)
            } else {
                format!("{hardware} · {} · {id}", self.text)
            };
            temperatures.insert(id, (name, value));
        }
        for child in self.children {
            child.collect(hardware, temperatures);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_cpu_and_gpu_temperature_sensors_distinct() {
        let json = r#"{"Text":"Host","Children":[
            {"Text":"CPU","HardwareId":"/cpu/0","Children":[
                {"Text":"Package","SensorId":"/cpu/0/temperature/0","Type":"Temperature","RawValue":47.5}]},
            {"Text":"GPU","HardwareId":"/gpu/0","Children":[
                {"Text":"Core","SensorId":"/gpu/0/temperature/0","Type":"Temperature","Value":"55,4 °C"},
                {"Text":"Core Load","SensorId":"/gpu/0/load/0","Type":"Load","RawValue":75}]}]}"#;
        let mut temperatures = Temperatures::new();
        serde_json::from_str::<Node>(json)
            .unwrap()
            .collect("", &mut temperatures);
        assert_eq!(temperatures.len(), 2);
        assert_eq!(temperatures["/cpu/0/temperature/0"].1, Some(47.5));
        assert_eq!(temperatures["/gpu/0/temperature/0"].1, Some(55.4));
    }
}
