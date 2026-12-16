use std::io;
use std::path::PathBuf;
use std::time::Duration;
pub const INTERVAL_SECONDS: std::ops::RangeInclusive<u64> = 5..=300;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    pub warning_percent: u16,
    pub interval_seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            warning_percent: 15,
            interval_seconds: 60,
        }
    }
}

impl Settings {
    pub fn interval(self) -> Duration {
        Duration::from_secs(self.interval_seconds)
    }

    pub fn load() -> io::Result<Self> {
        let text = match std::fs::read_to_string(settings_path()?) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut settings = Self::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("warning_percent", value)) => {
                    settings.warning_percent = value
                        .parse::<u16>()
                        .ok()
                        .filter(|value| *value <= 100)
                        .unwrap_or(settings.warning_percent);
                }
                Some(("interval_seconds", value)) => {
                    settings.interval_seconds = value
                        .parse::<u64>()
                        .ok()
                        .filter(|value| INTERVAL_SECONDS.contains(value))
                        .unwrap_or(settings.interval_seconds);
                }
                _ => {}
            }
        }
        Ok(settings)
    }

    pub fn save(self) -> io::Result<()> {
        let path = settings_path()?;
        std::fs::create_dir_all(path.parent().expect("settings path has a parent"))?;
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let result = std::fs::write(
            &temporary,
            format!(
                "warning_percent={}\ninterval_seconds={}\n",
                self.warning_percent, self.interval_seconds
            ),
        )
        .and_then(|()| std::fs::rename(&temporary, &path));
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
}

fn settings_path() -> io::Result<PathBuf> {
    Ok(data_directory()?.join("settings.conf"))
}

pub fn data_directory() -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA fehlt"))?;
    Ok(PathBuf::from(base).join("NZXT Battery Monitor"))
}
