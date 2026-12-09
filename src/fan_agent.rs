use crate::fans::FanMode;
use crate::hid::controllers;
use crate::profiles::Profiles;
use crate::system_info::Nvidia;
use crate::ui::{APP_ICON_RESOURCE_ID, FAN_AGENT_PREFERENCE_CHANGED, MAIN_WINDOW_CLASS};
use std::collections::BTreeMap;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, GetLastError,
    HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{PCWSTR, w};

pub const AGENT_ARG: &str = "--fan-agent";
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: PCWSTR = w!("NZXT Ctrl Fan Agent");
const LOCK: PCWSTR = w!(r"Local\NZXTCtrlFanAgent");
const TRAY_CLASS: PCWSTR = w!("NzxtCtrlFanAgentTray");
const SETTINGS_CHANGED: u32 = WM_APP + 1;
const TRAY_CALLBACK: u32 = WM_APP + 2;
const OPEN_APP: i32 = 1;
const STOP_AGENT: i32 = 2;
const TRAY_TIMER: usize = 1;
const SYNCHRONIZE: u32 = 0x0010_0000;
const POLL: Duration = Duration::from_secs(3);
const RESCAN: Duration = Duration::from_secs(12);
const RESEND: Duration = Duration::from_secs(15);

pub fn is_running() -> bool {
    let handle = unsafe { OpenMutexW(SYNCHRONIZE, 0, LOCK) };
    if handle.is_null() {
        return false;
    }
    drop(unsafe { OwnedHandle::from_raw_handle(handle) });
    true
}

pub fn notify_settings_changed() {
    unsafe {
        let window = FindWindowW(TRAY_CLASS, null());
        if !window.is_null() {
            PostMessageW(window, SETTINGS_CHANGED, 0, 0);
        }
    }
}

pub fn has_startup_entry() -> io::Result<bool> {
    let mut size = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

pub fn ensure_running() -> io::Result<()> {
    if is_running() {
        notify_settings_changed();
        return Ok(());
    }
    Command::new(std::env::current_exe()?)
        .arg(AGENT_ARG)
        .spawn()?;
    Ok(())
}

pub(crate) fn set_startup(enabled: bool) -> io::Result<()> {
    let status = if enabled {
        let exe = std::env::current_exe()?;
        let args = format!("\" {AGENT_ARG}\0");
        let command: Vec<u16> = std::iter::once(b'"' as u16)
            .chain(exe.as_os_str().encode_wide())
            .chain(args.encode_utf16())
            .collect();
        // Windows limits Run commands to 260 characters, excluding the terminator.
        if command.len() > 261 {
            return Err(io::Error::other(
                "Der Pfad zu NZXT Ctrl ist zu lang für den Windows-Autostart.",
            ));
        }
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ,
                command.as_ptr().cast(),
                size_of_val(command.as_slice()) as u32,
            )
        }
    } else {
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) };
        if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(());
        }
        status
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Autostart des Lüfter-Agenten konnte nicht aktualisiert werden. {}",
            io::Error::from_raw_os_error(status as i32)
        )))
    }
}

pub fn run() -> io::Result<()> {
    let handle = unsafe { CreateMutexW(null(), 0, LOCK) };
    let error = unsafe { GetLastError() };
    if handle.is_null() {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let _instance = unsafe { OwnedHandle::from_raw_handle(handle) };
    if error == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    let path = Profiles::path()?;
    let mut profiles = Profiles::load(&path)?;
    if !profiles.fan_agent_enabled() {
        return Ok(());
    }
    let (wake, updates) = mpsc::sync_channel(1);
    let _tray = TrayThread::start(wake.clone());
    let mut devices = Vec::new();
    let mut nvidia = None;
    let mut next_scan = Instant::now();
    let mut applied = BTreeMap::<String, (u8, Instant)>::new();
    loop {
        let now = Instant::now();
        if let Ok(updated) = Profiles::load(&path) {
            profiles = updated;
        }
        if !profiles.fan_agent_enabled() {
            return Ok(());
        }
        applied.retain(|key, _| profiles.fans.contains_key(key));
        if !profiles.fans.is_empty() {
            if now >= next_scan {
                if let Ok(found) = controllers() {
                    devices = found
                        .into_iter()
                        .filter(|device| device.fan_channels() != 0)
                        .collect();
                    applied.retain(|key, _| {
                        devices.iter().any(|device| {
                            (1..=device.fan_channels())
                                .any(|channel| *key == channel_key(&device.id, channel))
                        })
                    });
                }
                next_scan = now + RESCAN;
            }
            let has_mode = |mode| {
                profiles
                    .fans
                    .values()
                    .any(|settings| settings.mode == mode && settings.valid())
            };
            let cpu = has_mode(FanMode::Cpu)
                .then(|| crate::sensor_service::read_cpu().temperature)
                .flatten();
            let gpu = if has_mode(FanMode::Gpu) {
                if nvidia.is_none() {
                    nvidia = Nvidia::open();
                }
                nvidia.as_ref().and_then(Nvidia::temperature)
            } else {
                nvidia = None;
                None
            };
            for device in &devices {
                for channel in 1..=device.fan_channels() {
                    let key = channel_key(&device.id, channel);
                    let Some(&settings) =
                        profiles.fans.get(&key).filter(|settings| settings.valid())
                    else {
                        continue;
                    };
                    let duty = settings.duty(settings.temperature(cpu, gpu));
                    if applied.get(&key).is_some_and(|&(last, sent)| {
                        last == duty
                            && (settings.mode == FanMode::Manual
                                || now.duration_since(sent) < RESEND)
                    }) {
                        continue;
                    }
                    match device.set_fan_duty(channel, duty) {
                        Ok(()) => {
                            applied.insert(key, (duty, Instant::now()));
                        }
                        Err(_) => {
                            applied.remove(&key);
                        }
                    }
                }
            }
        }
        let _ = updates.recv_timeout(POLL);
    }
}

pub fn channel_key(device_id: &str, channel: u8) -> String {
    format!("fan/{device_id}/{channel}")
}

struct TrayThread {
    window: HWND,
    thread: Option<JoinHandle<()>>,
}

impl TrayThread {
    fn start(wake: SyncSender<()>) -> Option<Self> {
        let (ready, window) = mpsc::channel();
        // The native menu has a modal message loop. Keep sensor polling on the agent thread.
        let thread = thread::Builder::new()
            .name("fan-agent-tray".into())
            .spawn(move || {
                let Some(tray) = Tray::new(&wake) else {
                    return;
                };
                let _ = ready.send(tray.0 as usize);
                unsafe {
                    show_icon(tray.0);
                    SetTimer(tray.0, TRAY_TIMER, POLL.as_millis() as u32, None);
                    let mut message = MSG::default();
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            })
            .ok()?;
        Some(Self {
            window: window.recv().ok()? as HWND,
            thread: Some(thread),
        })
    }
}

impl Drop for TrayThread {
    fn drop(&mut self) {
        unsafe {
            PostMessageW(self.window, WM_CANCELMODE, 0, 0);
            PostMessageW(self.window, WM_CLOSE, 0, 0);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Tray(HWND);

impl Tray {
    fn new(wake: &SyncSender<()>) -> Option<Self> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(tray_window_proc),
                hInstance: instance,
                lpszClassName: TRAY_CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return None;
            }
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                TRAY_CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                std::ptr::from_ref(wake).cast(),
            );
            if window.is_null() {
                return None;
            }
            Some(Self(window))
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &icon_data(self.0));
            DestroyWindow(self.0);
        }
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

fn show_icon(window: HWND) {
    unsafe {
        let mut data = icon_data(window);
        data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        data.uCallbackMessage = TRAY_CALLBACK;
        data.hIcon = LoadIconW(GetModuleHandleW(null()), APP_ICON_RESOURCE_ID as PCWSTR);
        if data.hIcon.is_null() {
            data.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        copy_text(&mut data.szTip, "NZXT Ctrl – Lüfter-Agent läuft");
        // Re-add the icon if Explorer started or restarted since the previous poll.
        if Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
            Shell_NotifyIconW(NIM_ADD, &data);
        }
    }
}

fn copy_text(target: &mut [u16], text: &str) {
    let capacity = target.len() - 1;
    for (slot, unit) in target[..capacity].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

fn show_menu(window: HWND) -> io::Result<i32> {
    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point) == 0 {
            return Err(io::Error::last_os_error());
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return Err(io::Error::last_os_error());
        }
        let choice = if AppendMenuW(menu, MF_STRING, OPEN_APP as usize, w!("NZXT Ctrl öffnen")) != 0
            && AppendMenuW(
                menu,
                MF_STRING,
                STOP_AGENT as usize,
                w!("Lüfter-Agent beenden"),
            ) != 0
        {
            SetForegroundWindow(window);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                window,
                null(),
            );
            PostMessageW(window, WM_NULL, 0, 0);
            Ok(choice)
        } else {
            Err(io::Error::last_os_error())
        };
        DestroyMenu(menu);
        choice
    }
}

fn open_app() -> io::Result<()> {
    unsafe {
        let app = FindWindowW(MAIN_WINDOW_CLASS, null());
        if !app.is_null() {
            ShowWindowAsync(
                app,
                if IsIconic(app) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            SetForegroundWindow(app);
            return Ok(());
        }
    }
    let child = Command::new(std::env::current_exe()?).spawn()?;
    unsafe { AllowSetForegroundWindow(child.id()) };
    Ok(())
}

fn stop_agent(wake: &SyncSender<()>) -> io::Result<()> {
    let (_, startup) = Profiles::configure_fan_agent(&Profiles::path()?, Some(false))?;
    let _ = wake.try_send(());
    unsafe {
        let mut app = null_mut();
        loop {
            app = FindWindowExW(null_mut(), app, MAIN_WINDOW_CLASS, null());
            if app.is_null() {
                break;
            }
            PostMessageW(app, FAN_AGENT_PREFERENCE_CHANGED, 0, 0);
        }
    }
    startup
}

unsafe extern "system" fn tray_window_proc(
    window: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_NCCREATE => {
                let creation = &*(lp as *const CREATESTRUCTW);
                SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize);
            }
            WM_TIMER if wp == TRAY_TIMER => {
                show_icon(window);
                return 0;
            }
            SETTINGS_CHANGED | TRAY_CALLBACK => {
                let wake = &*(GetWindowLongPtrW(window, GWLP_USERDATA) as *const SyncSender<()>);
                if message == SETTINGS_CHANGED {
                    let _ = wake.try_send(());
                } else if lp as u32 == WM_RBUTTONUP {
                    let action = show_menu(window).and_then(|choice| match choice {
                        OPEN_APP => open_app(),
                        STOP_AGENT => stop_agent(wake),
                        _ => Ok(()),
                    });
                    if let Err(error) = action {
                        let mut data = icon_data(window);
                        data.uFlags = NIF_INFO;
                        data.dwInfoFlags = NIIF_ERROR;
                        copy_text(&mut data.szInfoTitle, "NZXT Ctrl – Lüfter-Agent");
                        copy_text(&mut data.szInfo, &error.to_string());
                        Shell_NotifyIconW(NIM_MODIFY, &data);
                    }
                }
                return 0;
            }
            WM_CLOSE => {
                EndMenu();
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(window, message, wp, lp)
    }
}
