use crate::hid::{MouseBattery, lift_elite_battery};
use std::collections::HashMap;
use std::ffi::CStr;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{FILETIME, HWND};
use windows_sys::Win32::System::Performance::*;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows_sys::core::w;

pub const READINGS_READY: u32 = WM_APP + 1;

#[derive(Default)]
pub struct Readings {
    pub cpu: Option<u8>,
    pub gpu: Option<u8>,
    pub ram: Option<u8>,
    pub ram_bytes: Option<(u64, u64)>,
    pub mouse: Option<MouseBattery>,
}

pub struct Monitor {
    pub readings: Receiver<Readings>,
    _stop: Sender<()>,
}

impl Monitor {
    pub fn start(window: HWND) -> io::Result<Self> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (send, readings) = mpsc::sync_channel(1);
        let window = window as usize;
        thread::Builder::new().spawn(move || {
            let gpu = GpuQuery::open();
            let mut cpu = cpu_times();
            let mut mouse = None;
            let mut next_mouse = Instant::now();
            loop {
                let now = Instant::now();
                if now >= next_mouse {
                    mouse = lift_elite_battery();
                    next_mouse = now + Duration::from_secs(10);
                }
                let reading = Readings {
                    cpu: cpu_usage(&mut cpu),
                    gpu: gpu.as_ref().and_then(GpuQuery::usage),
                    mouse,
                    ..memory_usage()
                };
                match send.try_send(reading) {
                    Ok(()) | Err(TrySendError::Full(_)) => unsafe {
                        PostMessageW(window as HWND, READINGS_READY, 0, 0);
                    },
                    Err(TrySendError::Disconnected(_)) => break,
                }
                if stopped.recv_timeout(Duration::from_secs(1))
                    != Err(mpsc::RecvTimeoutError::Timeout)
                {
                    break;
                }
            }
        })?;
        Ok(Self {
            readings,
            _stop: stop,
        })
    }
}

fn cpu_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    let ticks =
        |value: FILETIME| (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime);
    (unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0)
        .then(|| (ticks(idle), ticks(kernel) + ticks(user)))
}

fn cpu_usage(previous: &mut Option<(u64, u64)>) -> Option<u8> {
    let (idle, total) = cpu_times()?;
    let (last_idle, last_total) = previous.replace((idle, total))?;
    let total = total.checked_sub(last_total)?;
    let idle = idle.checked_sub(last_idle)?;
    (total > 0).then(|| ((total.saturating_sub(idle) as f64 / total as f64) * 100.0).round() as u8)
}

fn memory_usage() -> Readings {
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut memory) } == 0 {
        return Readings::default();
    }
    Readings {
        ram: Some(memory.dwMemoryLoad as u8),
        ram_bytes: Some((
            memory.ullTotalPhys.saturating_sub(memory.ullAvailPhys),
            memory.ullTotalPhys,
        )),
        ..Readings::default()
    }
}

struct GpuQuery {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl GpuQuery {
    fn open() -> Option<Self> {
        let mut handles = Self {
            query: null_mut(),
            counter: null_mut(),
        };
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut handles.query) != 0
                || PdhAddEnglishCounterW(
                    handles.query,
                    w!(r"\GPU Engine(*)\Utilization Percentage"),
                    0,
                    &mut handles.counter,
                ) != 0
            {
                return None;
            }
            PdhCollectQueryData(handles.query);
        }
        Some(handles)
    }

    fn usage(&self) -> Option<u8> {
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let (mut bytes, mut count) = (0, 0);
        let read = |bytes: &mut u32, count: &mut u32, buffer| unsafe {
            PdhGetFormattedCounterArrayA(self.counter, PDH_FMT_DOUBLE, bytes, count, buffer)
        };
        match read(&mut bytes, &mut count, null_mut()) {
            PDH_MORE_DATA => {}
            0 | PDH_CSTATUS_NO_INSTANCE => return Some(0),
            _ => return None,
        }
        // The API packs the instance names after the entries in the same aligned buffer.
        let mut buffer = vec![
            PDH_FMT_COUNTERVALUE_ITEM_A::default();
            (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_A>())
        ];
        if read(&mut bytes, &mut count, buffer.as_mut_ptr()) != 0 {
            return None;
        }
        // One physical engine has a separate instance for each process using it.
        let mut engines = HashMap::<&[u8], f64>::new();
        for item in buffer.get(..count as usize)? {
            if !matches!(
                item.FmtValue.CStatus,
                PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
            ) || item.szName.is_null()
            {
                continue;
            }
            let name = unsafe { CStr::from_ptr(item.szName.cast()) }.to_bytes();
            let Some(engine) = name.strip_prefix(b"pid_").and_then(|name| {
                name.iter()
                    .position(|&byte| byte == b'_')
                    .map(|index| &name[index + 1..])
            }) else {
                continue;
            };
            let usage = unsafe { item.FmtValue.Anonymous.doubleValue };
            if usage.is_finite() && usage >= 0.0 {
                *engines.entry(engine).or_default() += usage;
            }
        }
        engines
            .into_values()
            .reduce(f64::max)
            .map(|value| value.min(100.0).round() as u8)
    }
}

impl Drop for GpuQuery {
    fn drop(&mut self) {
        if !self.query.is_null() {
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}
