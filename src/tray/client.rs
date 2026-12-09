use std::io::{self, BufRead, BufReader, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, PostMessageW, WM_APP};

pub const BATTERY_UPDATE: u32 = WM_APP + 2;

pub struct Battery {
    pub percent: u8,
    pub voltage_mv: u16,
    pub charging: bool,
    pub connection: String,
    pub remaining_runtime: Option<Duration>,
}

pub struct BatteryMonitor {
    input: ChildStdin,
    pub updates: Receiver<Option<Battery>>,
    pub tray_visible: bool,
    pid: u32,
}

impl BatteryMonitor {
    pub fn start(window: HWND) -> io::Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg(super::ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let pid = child.id();
        let input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let (send, updates) = mpsc::channel();
        let window = window as usize;
        thread::Builder::new().spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let reading = (|| {
                    let mut fields = line.splitn(5, ' ');
                    Some(Battery {
                        percent: fields.next()?.parse().ok().filter(|&value| value <= 100)?,
                        charging: fields.next()? == "1",
                        voltage_mv: fields.next()?.parse().ok()?,
                        remaining_runtime: fields.next()?.parse().ok().map(Duration::from_secs),
                        connection: fields.next()?.to_owned(),
                    })
                })();
                if send.send(reading).is_err() {
                    break;
                }
                unsafe { PostMessageW(window as HWND, BATTERY_UPDATE, 0, 0) };
            }
            let _ = child.wait();
            drop(send);
            unsafe { PostMessageW(window as HWND, BATTERY_UPDATE, 0, 0) };
        })?;
        Ok(Self {
            input,
            updates,
            tray_visible: false,
            pid,
        })
    }

    pub fn open(&mut self) -> io::Result<()> {
        unsafe { AllowSetForegroundWindow(self.pid) };
        self.input.write_all(b"o")
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        self.input.write_all(b"r")
    }

    pub fn toggle_tray(&mut self) -> io::Result<()> {
        let visible = !self.tray_visible;
        self.input.write_all(if visible { b"1" } else { b"0" })?;
        self.tray_visible = visible;
        Ok(())
    }
}
