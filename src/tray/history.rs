use super::{battery::BatteryStatus, settings};
use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

pub const WINDOW_SECONDS: u64 = 24 * 60 * 60;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MIN_DISCHARGE_SECONDS: u64 = 15 * 60;
const MIN_DISCHARGE_POINTS: i32 = 3;

fn history_path() -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA fehlt"))?;
    Ok(PathBuf::from(base)
        .join("NZXT-Ctrl")
        .join("Battery-history.txt"))
}

pub fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Sample {
    pub time: u64,
    pub percentage: u16,
    pub charging: bool,
    pub continues: bool,
}

impl Sample {
    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split_whitespace();
        let sample = Self {
            time: fields.next()?.parse().ok()?,
            percentage: fields.next()?.parse().ok()?,
            charging: fields.next()?.parse().ok()?,
            continues: fields.next()?.parse().ok()?,
        };
        (sample.percentage <= 100 && fields.next().is_none()).then_some(sample)
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct History {
    pub samples: VecDeque<Sample>,
    #[serde(skip)]
    last_save: Option<Instant>,
    #[serde(skip)]
    continuous: bool,
    #[serde(skip)]
    dirty: bool,
}

impl History {
    pub fn samples_in_window(&self, now: u64) -> impl Iterator<Item = &Sample> + Clone {
        let start = now.saturating_sub(WINDOW_SECONDS);
        self.samples
            .iter()
            .filter(move |sample| (start..=now).contains(&sample.time))
    }

    pub fn load() -> io::Result<Self> {
        let (contents, dirty) = match std::fs::read_to_string(history_path()?) {
            Ok(contents) => (contents, false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match std::fs::read_to_string(settings::data_directory()?.join("history.txt")) {
                    Ok(contents) => (contents, true),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        return Ok(Self::default());
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };
        let now = timestamp();
        Ok(Self {
            samples: contents
                .lines()
                .filter_map(Sample::parse)
                .filter(|sample| (now.saturating_sub(WINDOW_SECONDS)..=now).contains(&sample.time))
                .collect(),
            dirty,
            ..Self::default()
        })
    }

    pub fn mark_gap(&mut self) {
        self.continuous = false;
    }

    pub fn remaining_runtime(&self) -> Option<Duration> {
        let current = self.samples.back()?;
        if current.charging {
            return None;
        }
        if current.percentage == 0 {
            return Some(Duration::ZERO);
        }

        let mut seconds = 0;
        let mut points = 0;
        for (previous, next) in self.samples.iter().zip(self.samples.iter().skip(1)) {
            if !next.continues || previous.charging || next.charging || next.time <= previous.time {
                continue;
            }
            let drop = i32::from(previous.percentage) - i32::from(next.percentage);
            // A jump up can indicate a charge that occurred between polls.
            if drop < -2 {
                continue;
            }
            seconds += next.time - previous.time;
            points += drop;
        }
        if seconds < MIN_DISCHARGE_SECONDS || points < MIN_DISCHARGE_POINTS {
            return None;
        }
        Some(Duration::from_secs(
            (u64::from(current.percentage) * seconds).div_ceil(points as u64),
        ))
    }

    pub fn record(&mut self, battery: &BatteryStatus, interval: Duration) {
        self.record_at(battery, interval, timestamp());
    }

    fn record_at(&mut self, battery: &BatteryStatus, interval: Duration, now: u64) {
        let start = now.saturating_sub(WINDOW_SECONDS);
        while self
            .samples
            .front()
            .is_some_and(|sample| sample.time < start)
        {
            self.samples.pop_front();
        }
        while self.samples.back().is_some_and(|sample| sample.time > now) {
            self.samples.pop_back();
            self.mark_gap();
        }
        let continues = self.continuous
            && self
                .samples
                .back()
                .is_some_and(|last| now - last.time <= interval.as_secs() + 10);
        if let Some(last) = self.samples.back_mut()
            && last.time == now
        {
            last.percentage = battery.percentage;
            last.charging = battery.charging;
            last.continues &= continues;
        } else {
            self.samples.push_back(Sample {
                time: now,
                percentage: battery.percentage,
                charging: battery.charging,
                continues,
            });
        }
        self.continuous = true;
        self.dirty = true;
    }

    pub fn checkpoint(&mut self) -> io::Result<bool> {
        if self
            .last_save
            .is_none_or(|last| last.elapsed() >= CHECKPOINT_INTERVAL)
        {
            self.last_save = Some(Instant::now());
            self.save()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        use std::fmt::Write as _;
        let mut contents = String::new();
        for sample in &self.samples {
            let _ = writeln!(
                contents,
                "{} {} {} {}",
                sample.time, sample.percentage, sample.charging, sample.continues
            );
        }
        let path = history_path()?;
        std::fs::create_dir_all(path.parent().expect("history path has a parent"))?;
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let result =
            std::fs::write(&temporary, contents).and_then(|()| std::fs::rename(&temporary, &path));
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_from_measured_discharge_across_sessions() {
        let history = History {
            samples: [
                (0, 60, false, false),
                (600, 58, false, true),
                (1200, 60, true, true),
                (1800, 65, false, true),
                (3600, 50, false, false),
                (3900, 49, false, true),
            ]
            .into_iter()
            .map(|(time, percentage, charging, continues)| Sample {
                time,
                percentage,
                charging,
                continues,
            })
            .collect(),
            ..History::default()
        };
        assert_eq!(
            history.remaining_runtime(),
            Some(Duration::from_secs(49 * 300))
        );
    }

    #[test]
    fn withholds_estimate_until_discharge_is_measurable_and_while_charging() {
        let mut history = History::default();
        let mut battery = BatteryStatus {
            percentage: 80,
            voltage_mv: 3800,
            charging: false,
        };
        let interval = Duration::from_secs(300);
        for time in [0, 300, 600, 900] {
            history.record_at(&battery, interval, time);
        }
        assert_eq!(history.remaining_runtime(), None);
        battery.percentage = 79;
        history.record_at(&battery, interval, 1200);
        assert_eq!(history.remaining_runtime(), None);
        battery.percentage = 77;
        history.record_at(&battery, interval, 1500);
        assert!(history.remaining_runtime().is_some());
        battery.charging = true;
        history.record_at(&battery, interval, 1800);
        assert_eq!(history.remaining_runtime(), None);
    }

    #[test]
    fn keeps_gaps_and_expires_samples_outside_the_window() {
        let mut history = History::default();
        let battery = BatteryStatus {
            percentage: 40,
            voltage_mv: 3800,
            charging: true,
        };
        let interval = Duration::from_secs(30);
        history.record_at(&battery, interval, 100);
        history.record_at(&battery, interval, 130);
        assert!(history.samples[1].continues);

        history.mark_gap();
        history.record_at(&battery, interval, 145);
        assert!(!history.samples[2].continues);
        assert!(history.samples[2].charging);

        history.record_at(&battery, interval, 200);
        assert!(!history.samples[3].continues);
        history.record_at(&battery, interval, WINDOW_SECONDS + 131);
        assert_eq!(history.samples.front().unwrap().time, 145);
        assert!(!history.samples.back().unwrap().continues);
    }
}
