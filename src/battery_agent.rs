use crate::tray::{BATTERY_UPDATE, BatteryMonitor, BatteryView, TrayEvents, settings};
use crate::ui::{MAIN_WINDOW_CLASS, OPEN_MOUSE};
use crate::windows_startup;
use std::cell::RefCell;
use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::process::{Child, Command};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{PCWSTR, w};

pub const ARG: &str = "--battery-agent";
const CLASS: PCWSTR = w!("NzxtCtrlBatteryAgent");
const RUN_VALUE: PCWSTR = w!("NZXT Ctrl Battery Agent");
const LOCK: PCWSTR = w!(r"Local\NZXT Ctrl Battery Agent");
const TIMER: usize = 1;
const REQUEST_VIEW: u32 = WM_APP + 20;
const REFRESH: u32 = WM_APP + 21;
const SAVE_SETTINGS: u32 = WM_APP + 22;
const TOGGLE_TRAY: u32 = WM_APP + 23;
const VIEW_TAG: usize = 1;
const MAX_VIEW_BYTES: usize = 4 * 1024 * 1024;

pub fn enabled() -> io::Result<bool> {
    windows_startup::has_entry(RUN_VALUE)
}

pub fn set_enabled(enabled: bool) -> io::Result<()> {
    windows_startup::set_entry(RUN_VALUE, ARG, enabled).map_err(|error| {
        io::Error::other(format!(
            "Akku-Autostart konnte nicht aktualisiert werden: {error}"
        ))
    })
}

fn window() -> HWND {
    unsafe { FindWindowW(CLASS, null()) }
}

#[derive(Default)]
pub struct Client {
    child: Option<Child>,
    pub view: Option<BatteryView>,
    agent: HWND,
}

impl Client {
    pub fn connect(&mut self) -> io::Result<()> {
        let agent = window();
        if self.agent != agent {
            self.view = None;
            self.agent = agent;
        }
        if !agent.is_null() {
            if self.view.is_none() {
                unsafe { PostMessageW(agent, REQUEST_VIEW, 0, 0) };
            }
        } else if self
            .child
            .as_mut()
            .map(Child::try_wait)
            .transpose()?
            .flatten()
            .is_some()
            || self.child.is_none()
        {
            self.child = Some(Command::new(std::env::current_exe()?).arg(ARG).spawn()?);
        }
        Ok(())
    }

    pub fn refresh(&self) -> io::Result<()> {
        post(REFRESH, 0, 0)
    }

    pub fn toggle_tray(&self) -> io::Result<()> {
        post(TOGGLE_TRAY, 0, 0)
    }

    pub fn save_settings(&self, settings: settings::Settings) -> io::Result<()> {
        post(
            SAVE_SETTINGS,
            usize::from(settings.warning_percent),
            settings.interval_seconds as isize,
        )
    }

    /// The caller must pass the data from the current WM_COPYDATA message.
    pub unsafe fn receive(&mut self, sender: HWND, data: LPARAM) -> bool {
        if sender.is_null() || sender != window() {
            return false;
        }
        let Some(data) = (unsafe { (data as *const COPYDATASTRUCT).as_ref() }) else {
            return false;
        };
        let len = data.cbData as usize;
        if data.dwData != VIEW_TAG || data.lpData.is_null() || len == 0 || len > MAX_VIEW_BYTES {
            return false;
        }
        let bytes = unsafe { std::slice::from_raw_parts(data.lpData.cast(), len) };
        let Ok(view) = serde_json::from_slice(bytes) else {
            return false;
        };
        self.agent = sender;
        self.view = Some(view);
        true
    }
}

fn post(message: u32, wparam: WPARAM, lparam: LPARAM) -> io::Result<()> {
    let agent = window();
    if agent.is_null() || unsafe { PostMessageW(agent, message, wparam, lparam) } == 0 {
        return Err(io::Error::other(
            "Akkuüberwachung ist noch nicht verfügbar.",
        ));
    }
    Ok(())
}

struct Agent {
    monitor: BatteryMonitor,
    events: TrayEvents,
}

pub fn run() -> io::Result<()> {
    let lock = unsafe { CreateMutexW(null(), 0, LOCK) };
    if lock.is_null() {
        return Err(io::Error::last_os_error());
    }
    let duplicate = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _lock = unsafe { OwnedHandle::from_raw_handle(lock) };
    if duplicate || unsafe { FindWindowW(MAIN_WINDOW_CLASS, null()) }.is_null() && !enabled()? {
        return Ok(());
    }

    let agent = RefCell::new(None::<Agent>);
    let instance = unsafe { GetModuleHandleW(null()) };
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let window = unsafe {
        CreateWindowExW(
            0,
            CLASS,
            null(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            std::ptr::from_ref(&agent).cast(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    let result = run_window(window, &agent);
    if unsafe { IsWindow(window) } != 0 {
        unsafe { DestroyWindow(window) };
    }
    result
}

fn run_window(window: HWND, agent: &RefCell<Option<Agent>>) -> io::Result<()> {
    *agent.borrow_mut() = Some(Agent {
        events: TrayEvents::start(window),
        monitor: BatteryMonitor::start(window)?,
    });
    if unsafe { SetTimer(window, TIMER, 1000, None) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
            -1 => return Err(io::Error::last_os_error()),
            0 => return Ok(()),
            _ => unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            },
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCCREATE => unsafe {
            let creation = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize);
        },
        WM_CLOSE | WM_ENDSESSION if message == WM_CLOSE || wparam != 0 => {
            unsafe { DestroyWindow(window) };
            return 0;
        }
        WM_DESTROY => unsafe {
            KillTimer(window, TIMER);
            PostQuitMessage(0);
            return 0;
        },
        WM_NCDESTROY => unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        },
        WM_TIMER | BATTERY_UPDATE | REQUEST_VIEW | REFRESH | SAVE_SETTINGS | TOGGLE_TRAY => {
            let state = unsafe {
                (GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<Option<Agent>>).as_ref()
            };
            if let Some(state) = state
                && let Ok(mut state) = state.try_borrow_mut()
                && let Some(agent) = state.as_mut()
            {
                agent.handle(window, message, wparam, lparam);
            }
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Agent {
    fn handle(&mut self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) {
        match message {
            WM_TIMER => {
                self.monitor.expire_warning_icon();
                if unsafe { FindWindowW(MAIN_WINDOW_CLASS, null()) }.is_null()
                    && !enabled().unwrap_or(false)
                {
                    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
                }
                return;
            }
            REQUEST_VIEW => {}
            BATTERY_UPDATE => match self.monitor.update(&self.events) {
                Ok(true) => {
                    if let Err(error) = open_mouse() {
                        self.set_status(error.to_string());
                    }
                }
                Ok(false) => {}
                Err(_) => {
                    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
                    return;
                }
            },
            REFRESH => {
                if self.monitor.refresh().is_err() {
                    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
                }
                return;
            }
            SAVE_SETTINGS => {
                if wparam <= 100 && settings::INTERVAL_SECONDS.contains(&(lparam as u64)) {
                    let result = self.monitor.apply_settings(settings::Settings {
                        warning_percent: wparam as u16,
                        interval_seconds: lparam as u64,
                    });
                    self.set_status(match result {
                        Ok(()) => "Gespeichert".into(),
                        Err(error) => error.to_string(),
                    });
                }
            }
            TOGGLE_TRAY => {
                if let Err(error) = self.monitor.toggle_tray() {
                    self.set_status(error.to_string());
                }
            }
            _ => return,
        }
        self.publish(window);
    }

    fn set_status(&mut self, status: String) {
        self.monitor.view.settings_status = status;
        self.monitor.view.settings_revision += 1;
    }

    fn publish(&self, window: HWND) {
        let mut app = unsafe { FindWindowW(MAIN_WINDOW_CLASS, null()) };
        if app.is_null() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec(&self.monitor.view) else {
            return;
        };
        if bytes.len() > MAX_VIEW_BYTES {
            return;
        }
        let data = COPYDATASTRUCT {
            dwData: VIEW_TAG,
            cbData: bytes.len() as u32,
            lpData: bytes.as_ptr().cast_mut().cast(),
        };
        while !app.is_null() {
            unsafe {
                SendMessageTimeoutW(
                    app,
                    WM_COPYDATA,
                    window as usize,
                    std::ptr::from_ref(&data) as isize,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    200,
                    null_mut(),
                );
            }
            app = unsafe { FindWindowExW(null_mut(), app, MAIN_WINDOW_CLASS, null()) };
        }
    }
}

fn open_mouse() -> io::Result<()> {
    let app = unsafe { FindWindowW(MAIN_WINDOW_CLASS, null()) };
    if app.is_null() {
        let child = Command::new(std::env::current_exe()?)
            .arg("--open-mouse")
            .spawn()?;
        unsafe { AllowSetForegroundWindow(child.id()) };
    } else {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(app, &mut pid);
            AllowSetForegroundWindow(pid);
            PostMessageW(app, OPEN_MOUSE, 0, 0);
        }
    }
    Ok(())
}
