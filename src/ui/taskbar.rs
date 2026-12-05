use crate::hid::MouseBattery;
use crate::system_info::Readings;
use std::io::{self, BufRead, BufReader, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, PostMessageW, WM_APP};

pub const COMPANION_UPDATE: u32 = WM_APP + 2;
const EXECUTABLE: &str = "batteryhub-nzxt.exe";
const OPEN_BATTERY_OVERVIEW: u8 = 4;

fn companion_command() -> io::Result<Command> {
    let exe = std::env::current_exe()?.with_file_name(EXECUTABLE);
    if !exe.is_file() {
        return Err(io::Error::other(format!(
            "{EXECUTABLE} fehlt neben NZXT Ctrl. Erstelle sie mit integration/build-batteryhub.ps1."
        )));
    }
    Ok(Command::new(exe))
}

pub fn open_battery_overview() -> io::Result<()> {
    let child = companion_command()?
        .arg("--nzxt-battery-overview")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    unsafe { AllowSetForegroundWindow(child.id()) };
    Ok(())
}

#[derive(Default)]
struct Update {
    latest: Option<Readings>,
    exited: bool,
    incompatible: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Displays {
    pub system: bool,
    pub battery: bool,
}

impl Displays {
    pub fn any(self) -> bool {
        self.system || self.battery
    }

    fn mask(self) -> u8 {
        u8::from(self.system) | (u8::from(self.battery) << 1)
    }
}

pub struct Widget {
    lifetime: Option<ChildStdin>,
    update: Arc<Mutex<Update>>,
    pub displays: Displays,
    pid: u32,
}

impl Widget {
    pub fn start(window: HWND, displays: Displays) -> io::Result<Self> {
        let mut child = companion_command()?
            .env("NZXT_TASKBAR_DISPLAYS", displays.mask().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let lifetime = child.stdin.take();
        let pid = child.id();
        let output = child.stdout.take().expect("piped stdout");
        let update = Arc::new(Mutex::new(Update::default()));
        let window = window as usize;
        let readings = Arc::clone(&update);
        thread::Builder::new().spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Some(sample) = parse_readings(&line) {
                    readings.lock().unwrap().latest = Some(sample);
                    unsafe { PostMessageW(window as HWND, COMPANION_UPDATE, 0, 0) };
                } else if matches!(
                    line.split_once('\t'),
                    Some(("NZXT1" | "NZXT2" | "NZXT3", _))
                ) {
                    readings.lock().unwrap().incompatible = true;
                    unsafe { PostMessageW(window as HWND, COMPANION_UPDATE, 0, 0) };
                    break;
                }
            }
        })?;
        let exit = Arc::clone(&update);
        thread::Builder::new().spawn(move || {
            let _ = child.wait();
            exit.lock().unwrap().exited = true;
            unsafe { PostMessageW(window as HWND, COMPANION_UPDATE, 0, 0) };
        })?;
        Ok(Self {
            lifetime,
            update,
            displays,
            pid,
        })
    }

    pub fn set_displays(&mut self, displays: Displays) -> io::Result<()> {
        if displays.any() {
            let pipe = self.lifetime.as_mut().ok_or_else(|| {
                io::Error::other("Die BatteryHub-Taskleistenanzeige wird gerade beendet.")
            })?;
            pipe.write_all(&[displays.mask()])?;
            self.displays = displays;
        } else {
            self.stop();
        }
        Ok(())
    }

    pub fn open_battery_overview(&mut self) -> io::Result<()> {
        match self.lifetime.as_mut() {
            Some(pipe) => {
                unsafe { AllowSetForegroundWindow(self.pid) };
                pipe.write_all(&[OPEN_BATTERY_OVERVIEW])
            }
            None => open_battery_overview(),
        }
    }

    pub fn stop(&mut self) {
        // Closing the pipe lets BatteryHub destroy its own widgets and restore taskbar layout.
        self.lifetime.take();
        self.displays = Displays::default();
    }

    pub fn stopping(&self) -> bool {
        self.lifetime.is_none()
    }

    pub fn take_update(&self) -> (Option<Readings>, bool, bool) {
        let mut update = self.update.lock().unwrap();
        (
            update.latest.take(),
            update.exited,
            std::mem::take(&mut update.incompatible),
        )
    }
}

fn parse_readings(line: &str) -> Option<Readings> {
    let fields: Vec<_> = line.split('\t').collect();
    let ["NZXT4", cpu, gpu, ram, used, total, mouse, charging] = fields.as_slice() else {
        return None;
    };
    let percent = |text: &str| text.parse::<u8>().ok().filter(|&value| value <= 100);
    let (used, total) = (used.parse().ok()?, total.parse().ok()?);
    Some(Readings {
        cpu: percent(cpu),
        gpu: percent(gpu),
        ram: percent(ram),
        ram_bytes: (total > 0 && used <= total).then_some((used, total)),
        mouse: percent(mouse).map(|percent| MouseBattery {
            percent,
            charging: *charging == "1",
        }),
    })
}
