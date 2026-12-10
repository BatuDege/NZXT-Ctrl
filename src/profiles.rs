use crate::fans::FanSettings;
use crate::lighting::Color;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::null;
use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::core::w;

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
    pub apply_lighting_on_startup: Option<bool>,
    pub fans: BTreeMap<String, FanSettings>,
    pub fan_agent_enabled: Option<bool>,
}

impl Profiles {
    pub fn active_lighting(&self) -> Option<&ChannelSettings> {
        self.active.as_ref().and_then(|name| self.saved.get(name))
    }

    pub fn apply_lighting_on_startup(&self) -> bool {
        self.apply_lighting_on_startup.unwrap_or(true)
    }

    pub fn fan_agent_enabled(&self) -> bool {
        self.fan_agent_enabled.unwrap_or(true)
    }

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

    pub fn update(path: &Path, update: impl FnOnce(&mut Self)) -> io::Result<Self> {
        let _lock = ProfileWriteLock::acquire()?;
        let mut profiles = Self::load(path)?;
        update(&mut profiles);
        profiles.save(path)?;
        Ok(profiles)
    }

    pub fn configure_fan_agent(
        path: &Path,
        enabled: Option<bool>,
    ) -> io::Result<(Self, io::Result<()>)> {
        let _lock = ProfileWriteLock::acquire()?;
        let mut profiles = Self::load(path)?;
        if let Some(enabled) = enabled {
            profiles.fan_agent_enabled = Some(enabled);
            profiles.save(path)?;
        }
        // Keep the saved switch authoritative even if Windows rejects the startup entry.
        let startup = crate::fan_agent::set_startup(profiles.fan_agent_enabled());
        Ok((profiles, startup))
    }

    fn save(&self, path: &Path) -> io::Result<()> {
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

// Both the desktop window and the tray agent update the same profile file.
struct ProfileWriteLock(OwnedHandle);

impl ProfileWriteLock {
    fn acquire() -> io::Result<Self> {
        let handle = unsafe { CreateMutexW(null(), 0, w!(r"Local\NZXTCtrlProfilesWrite")) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), 2000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            WAIT_TIMEOUT => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Die Profile werden gerade gespeichert.",
            )),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for ProfileWriteLock {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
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

    #[test]
    fn startup_lighting_defaults_to_enabled_and_preserves_opt_out() {
        let mut profiles: Profiles = serde_json::from_str(r#"{"saved":{},"active":null}"#).unwrap();
        assert!(profiles.apply_lighting_on_startup());

        profiles.apply_lighting_on_startup = Some(false);
        let decoded: Profiles =
            serde_json::from_slice(&serde_json::to_vec(&profiles).unwrap()).unwrap();
        assert!(!decoded.apply_lighting_on_startup());
    }
}
