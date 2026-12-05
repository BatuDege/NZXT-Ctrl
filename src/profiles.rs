use crate::fans::FanSettings;
use crate::lighting::Color;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub color: Color,
    pub brightness: u8,
    pub on: bool,
}

impl Default for Setting {
    fn default() -> Self {
        Self {
            color: Color::DEFAULT,
            brightness: 100,
            on: true,
        }
    }
}

impl Setting {
    pub fn output(self) -> Color {
        if self.on {
            self.color.dimmed(self.brightness)
        } else {
            Color::BLACK
        }
    }
}

pub type ChannelSettings = BTreeMap<String, Setting>;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    pub names: BTreeMap<String, String>,
    pub saved: BTreeMap<String, ChannelSettings>,
    pub active: Option<String>,
    pub fans: BTreeMap<String, FanSettings>,
}

impl Profiles {
    pub fn path() -> io::Result<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| io::Error::other("LOCALAPPDATA ist nicht verfügbar."))?;
        Ok(PathBuf::from(local).join("NZXT-Ctrl").join("profiles.json"))
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        match File::open(path) {
            Ok(file) => serde_json::from_reader(io::BufReader::new(file)).map_err(io::Error::from),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("Profilordner fehlt."))?;
        fs::create_dir_all(directory)?;
        let temp = directory.join(format!("profiles.{}.tmp", std::process::id()));
        let mut file = File::create(&temp)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, path)
    }

    pub fn remember_name(&mut self, key: &str, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.names.remove(key);
        } else {
            self.names.insert(key.to_owned(), name.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_keep_names_and_independent_channel_settings() {
        let mut profiles = Profiles::default();
        let dimmed = Setting {
            brightness: 42,
            ..Setting::default()
        };
        let off = Setting {
            on: false,
            ..Setting::default()
        };
        profiles.remember_name("2020:controller/1", " Back ");
        profiles.remember_name("fan/2020:controller/1", " Vorne ");
        let fan = FanSettings {
            mode: crate::fans::FanMode::Gpu,
            ..FanSettings::default()
        };
        profiles.fans.insert("fan/2020:controller/1".into(), fan);
        profiles.saved.insert(
            "Abends".into(),
            BTreeMap::from([
                ("2020:controller/1".into(), dimmed),
                ("2012:controller/1".into(), off),
            ]),
        );
        let decoded: Profiles =
            serde_json::from_slice(&serde_json::to_vec(&profiles).unwrap()).unwrap();
        assert_eq!(decoded.names["2020:controller/1"], "Back");
        assert_eq!(decoded.names["fan/2020:controller/1"], "Vorne");
        assert_eq!(decoded.fans["fan/2020:controller/1"], fan);
        assert_eq!(decoded.saved["Abends"]["2020:controller/1"], dimmed);
        assert_eq!(
            decoded.saved["Abends"]["2012:controller/1"].output(),
            Color::BLACK
        );
    }

    #[test]
    fn existing_profiles_do_not_apply_new_fan_settings() {
        let profiles: Profiles =
            serde_json::from_str(r#"{"names":{},"saved":{},"active":null}"#).unwrap();
        assert!(profiles.fans.is_empty());
    }
}
