use crate::lighting::Color;
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    COMBOBOXINFO, DRAWITEMSTRUCT, EM_SETLIMITTEXT, EM_SETMARGINS, GetComboBoxInfo, ODS_DISABLED,
    ODS_FOCUS, ODS_SELECTED,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{PCWSTR, w};

pub const WIDTH: i32 = 900;

// GDI expects COLORREF values in BGR byte order.
const fn rgb(hex: u32) -> u32 {
    hex.swap_bytes() >> 8
}

pub const BACKGROUND: u32 = rgb(0x141419);
pub const PANEL: u32 = rgb(0x202027);
pub const BORDER: u32 = rgb(0x3B3B48);
pub const INPUT: u32 = rgb(0x2D2D38);
pub const TEXT: u32 = rgb(0xF5F4F9);
pub const MUTED: u32 = rgb(0xB4B2C2);
pub const ACCENT: u32 = rgb(0xC2A3FF);
const ACCENT_SURFACE: u32 = rgb(0x382E49);
const CONTROL_EDGE: u32 = rgb(0x52515F);
const PRIMARY: isize = 1 << 24;
const SWATCH: isize = 1 << 25;
const IN_PANEL: isize = 1 << 26;
const ACCENT_LABEL: isize = 1 << 27;
const POWER: isize = 1 << 28;
const POWER_ON: isize = 1 << 29;
const LEFT_ALIGNED: isize = 1 << 30;
const SS_NOPREFIX: u32 = 0x80;

pub struct Theme {
    pub normal: HFONT,
    pub small: HFONT,
    pub heading: HFONT,
    pub title: HFONT,
    pub input: HBRUSH,
    pub background: HBRUSH,
    panel: HBRUSH,
}

impl Theme {
    pub fn new() -> Self {
        Self {
            normal: font(15, 400),
            small: font(14, 400),
            heading: font(21, 600),
            title: font(36, 650),
            input: unsafe { CreateSolidBrush(INPUT) },
            background: unsafe { CreateSolidBrush(BACKGROUND) },
            panel: unsafe { CreateSolidBrush(PANEL) },
        }
    }

    pub fn edit_colors(&self, dc: HDC) -> isize {
        unsafe {
            SetTextColor(dc, TEXT);
            SetBkColor(dc, INPUT);
        }
        self.input as isize
    }

    pub fn label_colors(&self, dc: HDC, window: HWND) -> isize {
        let tag = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) };
        let panel = tag & IN_PANEL != 0;
        let text = if tag & ACCENT_LABEL != 0 {
            ACCENT
        } else if unsafe { SendMessageW(window, WM_GETFONT, 0, 0) } == self.small as isize {
            MUTED
        } else {
            TEXT
        };
        unsafe {
            SetBkMode(dc, OPAQUE as i32);
            SetTextColor(dc, text);
            SetBkColor(dc, if panel { PANEL } else { BACKGROUND });
        }
        if panel {
            self.panel as isize
        } else {
            self.background as isize
        }
    }

    pub fn draw_background(&self, dc: HDC, rect: &RECT) {
        unsafe { FillRect(dc, rect, self.background) };
    }
}

impl Drop for Theme {
    fn drop(&mut self) {
        for handle in [
            self.normal,
            self.small,
            self.heading,
            self.title,
            self.input,
            self.background,
            self.panel,
        ] {
            unsafe { DeleteObject(handle) };
        }
    }
}

fn font(size: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            w!("Segoe UI"),
        )
    }
}

pub struct Layout {
    parent: HWND,
    panel: bool,
    controls: Vec<(HWND, [i32; 4])>,
}

impl Layout {
    pub fn new(parent: HWND, panel: bool) -> Self {
        Self {
            parent,
            panel,
            controls: Vec::new(),
        }
    }

    fn add(
        &mut self,
        class: PCWSTR,
        text: &str,
        style: u32,
        bounds: [i32; 4],
        font: HFONT,
    ) -> io::Result<HWND> {
        let [x, y, width, height] = bounds;
        let handle = unsafe {
            CreateWindowExW(
                0,
                class,
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                width,
                height,
                self.parent,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        unsafe { SendMessageW(handle, WM_SETFONT, font as usize, 1) };
        if self.panel {
            mark_panel(handle);
        }
        self.controls.push((handle, bounds));
        Ok(handle)
    }

    pub fn label(&mut self, text: &str, bounds: [i32; 4], font: HFONT) -> io::Result<HWND> {
        self.add(w!("STATIC"), text, SS_NOPREFIX, bounds, font)
    }

    pub fn button(
        &mut self,
        text: &str,
        bounds: [i32; 4],
        font: HFONT,
        primary: bool,
    ) -> io::Result<HWND> {
        let handle = self.add(
            w!("BUTTON"),
            text,
            WS_TABSTOP | BS_OWNERDRAW as u32,
            bounds,
            font,
        )?;
        if primary {
            add_tag(handle, PRIMARY);
        }
        Ok(handle)
    }

    pub fn edit(
        &mut self,
        text: &str,
        bounds: [i32; 4],
        font: HFONT,
        numeric: bool,
    ) -> io::Result<HWND> {
        self.edit_control(text, bounds, font, numeric, 0)
    }

    pub fn framed_edit(
        &mut self,
        text: &str,
        bounds: [i32; 4],
        font: HFONT,
        numeric: bool,
    ) -> io::Result<HWND> {
        let handle = self.edit_control(text, bounds, font, numeric, WS_BORDER)?;
        unsafe { SetWindowSubclass(handle, Some(framed_edit_proc), 0, 0) };
        Ok(handle)
    }

    fn edit_control(
        &mut self,
        text: &str,
        bounds: [i32; 4],
        font: HFONT,
        numeric: bool,
        frame_style: u32,
    ) -> io::Result<HWND> {
        let style = if numeric {
            (ES_NUMBER | ES_CENTER) as u32
        } else {
            ES_AUTOHSCROLL as u32
        };
        let handle = self.add(
            w!("EDIT"),
            text,
            WS_TABSTOP | style | frame_style,
            bounds,
            font,
        )?;
        unsafe {
            SendMessageW(handle, EM_SETLIMITTEXT, if numeric { 3 } else { 80 }, 0);
            SendMessageW(handle, EM_SETMARGINS, 3, 0x0008_0008);
        }
        Ok(handle)
    }

    pub fn profile_box(&mut self, bounds: [i32; 4], font: HFONT) -> io::Result<HWND> {
        let handle = self.add(
            w!("COMBOBOX"),
            "",
            WS_TABSTOP | WS_VSCROLL | WS_CLIPCHILDREN | CBS_DROPDOWN as u32,
            bounds,
            font,
        )?;
        unsafe {
            SendMessageW(handle, CB_LIMITTEXT, 80, 0);
            SetWindowSubclass(handle, Some(dropdown_proc), 0, 0);
        }
        Ok(handle)
    }

    pub fn choices(&mut self, items: &[&str], bounds: [i32; 4], font: HFONT) -> io::Result<HWND> {
        let handle = self.add(
            w!("COMBOBOX"),
            "",
            WS_TABSTOP | WS_CLIPCHILDREN | CBS_DROPDOWNLIST as u32,
            bounds,
            font,
        )?;
        for item in items {
            unsafe { SendMessageW(handle, CB_ADDSTRING, 0, wide(item).as_ptr() as isize) };
        }
        unsafe { SetWindowSubclass(handle, Some(dropdown_proc), 0, 0) };
        Ok(handle)
    }

    pub fn position(&self, left: i32, scroll: i32) {
        // The parent repaints the complete control tree after every layout has moved.
        // Copying pixels here can transfer parts of a sibling into its new position.
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOCOPYBITS;
        unsafe {
            let mut batch = BeginDeferWindowPos(self.controls.len() as i32);
            for &(window, [x, y, ..]) in &self.controls {
                if batch.is_null() {
                    break;
                }
                batch =
                    DeferWindowPos(batch, window, null_mut(), x + left, y - scroll, 0, 0, flags);
            }
            if !batch.is_null() && EndDeferWindowPos(batch) != 0 {
                return;
            }
            for &(window, [x, y, ..]) in &self.controls {
                SetWindowPos(window, null_mut(), x + left, y - scroll, 0, 0, flags);
            }
        }
    }

    pub fn show(&self, visible: bool) {
        let command = if visible { SW_SHOWNA } else { SW_HIDE };
        for &(control, _) in &self.controls {
            unsafe { ShowWindow(control, command) };
        }
    }

    pub fn clear(&mut self) {
        for (window, _) in self.controls.drain(..) {
            unsafe { DestroyWindow(window) };
        }
    }
}

unsafe extern "system" fn framed_edit_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(window, Some(framed_edit_proc), id);
        }
        let result = DefSubclassProc(window, message, wparam, lparam);
        if matches!(message, WM_NCPAINT | WM_SETFOCUS | WM_KILLFOCUS) {
            let mut bounds = RECT::default();
            if GetWindowRect(window, &mut bounds) != 0 {
                let area = RECT {
                    left: 0,
                    top: 0,
                    right: bounds.right - bounds.left,
                    bottom: bounds.bottom - bounds.top,
                };
                let dc = GetWindowDC(window);
                if !dc.is_null() {
                    let color = if GetFocus() == window {
                        ACCENT
                    } else {
                        CONTROL_EDGE
                    };
                    let old = SetDCBrushColor(dc, color);
                    FrameRect(dc, &area, GetStockObject(DC_BRUSH));
                    SetDCBrushColor(dc, old);
                    ReleaseDC(window, dc);
                }
            }
        }
        result
    }
}

unsafe extern "system" fn dropdown_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match message {
            WM_PAINT => {
                if wparam != 0 {
                    draw_dropdown(window, wparam as HDC);
                    return 0;
                }
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                draw_dropdown(window, dc);
                EndPaint(window, &paint);
                return 0;
            }
            WM_PRINTCLIENT => {
                draw_dropdown(window, wparam as HDC);
                return 0;
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(window, Some(dropdown_proc), id);
            }
            _ => {}
        }
        let result = DefSubclassProc(window, message, wparam, lparam);
        if matches!(
            message,
            WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_CAPTURECHANGED
                | CB_SETCURSEL
                | WM_SETFOCUS
                | WM_KILLFOCUS
        ) {
            InvalidateRect(window, null(), 0);
        }
        result
    }
}

fn draw_dropdown(window: HWND, dc: HDC) {
    let mut bounds = RECT::default();
    let mut info = COMBOBOXINFO {
        cbSize: size_of::<COMBOBOXINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetClientRect(window, &mut bounds) == 0 || GetComboBoxInfo(window, &mut info) == 0 {
            return;
        }
        let focus = GetFocus();
        let open = SendMessageW(window, CB_GETDROPPEDSTATE, 0, 0) != 0;
        let edge = if open || focus == window || focus == info.hwndItem {
            ACCENT
        } else {
            CONTROL_EDGE
        };
        let old_color = SetDCBrushColor(dc, PANEL);
        FillRect(dc, &bounds, GetStockObject(DC_BRUSH));
        SetDCBrushColor(dc, old_color);
        rounded(dc, &bounds, INPUT, edge, 7);
        if GetWindowLongW(window, GWL_STYLE) as u32 & CBS_DROPDOWNLIST as u32
            == CBS_DROPDOWNLIST as u32
        {
            let mut label = info.rcItem;
            label.left += 6;
            let font = SendMessageW(window, WM_GETFONT, 0, 0) as HFONT;
            let old_font = SelectObject(dc, font);
            let old_mode = SetBkMode(dc, TRANSPARENT as i32);
            let old_text = SetTextColor(dc, TEXT);
            let text = wide(&get_text(window));
            DrawTextW(
                dc,
                text.as_ptr(),
                -1,
                &mut label,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SetTextColor(dc, old_text);
            SetBkMode(dc, old_mode);
            SelectObject(dc, old_font);
        }

        let button = info.rcButton;
        rounded(dc, &button, ACCENT_SURFACE, ACCENT_SURFACE, 5);
        let x = (button.left + button.right) / 2;
        let y = (button.top + button.bottom) / 2;
        let direction = if open { -1 } else { 1 };
        let chevron = [
            POINT {
                x: x - 4,
                y: y - 2 * direction,
            },
            POINT {
                x,
                y: y + 2 * direction,
            },
            POINT {
                x: x + 4,
                y: y - 2 * direction,
            },
        ];
        let pen = CreatePen(PS_SOLID, 2, ACCENT);
        if !pen.is_null() {
            let old = SelectObject(dc, pen);
            Polyline(dc, chevron.as_ptr(), chevron.len() as i32);
            SelectObject(dc, old);
            DeleteObject(pen);
        }
    }
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_dropdown_draws_an_accent_button_and_keeps_native_selection() {
        unsafe {
            let parent = CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                300,
                240,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!parent.is_null());
            let theme = Theme::new();
            let combo = Layout::new(parent, true)
                .profile_box([0, 0, 255, 230], theme.normal)
                .unwrap();
            SendMessageW(combo, CB_ADDSTRING, 0, w!("Blue") as isize);
            SendMessageW(combo, CB_SETCURSEL, 0, 0);
            assert_eq!(get_text(combo), "Blue");
            let mode = Layout::new(parent, true)
                .choices(&["Manuell", "CPU-Kurve"], [0, 40, 150, 100], theme.normal)
                .unwrap();
            SendMessageW(mode, CB_SETCURSEL, 1, 0);
            assert_eq!(get_text(mode), "CPU-Kurve");

            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, 255, 40);
            let previous = SelectObject(dc, bitmap);
            SendMessageW(combo, WM_PRINTCLIENT, dc as usize, 0);
            let mut info = COMBOBOXINFO {
                cbSize: size_of::<COMBOBOXINFO>() as u32,
                ..Default::default()
            };
            assert_ne!(GetComboBoxInfo(combo, &mut info), 0);
            let button = info.rcButton;
            let button_ink = GetPixel(dc, button.left + 3, (button.top + button.bottom) / 2 + 5);
            SelectObject(dc, previous);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            DestroyWindow(parent);
            assert_eq!(button_ink, ACCENT_SURFACE);
        }
    }
}

pub fn set_text(window: HWND, text: &str) {
    unsafe { SetWindowTextW(window, wide(text).as_ptr()) };
}

pub fn get_text(window: HWND) -> String {
    unsafe {
        let mut buffer = vec![0; GetWindowTextLengthW(window).max(0) as usize + 1];
        let len = GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32);
        String::from_utf16_lossy(&buffer[..len as usize])
    }
}

pub fn update_swatch(button: HWND, color: Color) {
    unsafe {
        let panel = GetWindowLongPtrW(button, GWLP_USERDATA) & IN_PANEL;
        SetWindowLongPtrW(
            button,
            GWLP_USERDATA,
            SWATCH | panel | as_colorref(color) as isize,
        );
    }
    set_text(
        button,
        &format!("#{:02X}{:02X}{:02X}", color.red, color.green, color.blue),
    );
    unsafe { InvalidateRect(button, null(), 0) };
}

pub fn update_power(button: HWND, on: bool) {
    unsafe {
        let tag = GetWindowLongPtrW(button, GWLP_USERDATA) & !POWER_ON;
        SetWindowLongPtrW(
            button,
            GWLP_USERDATA,
            tag | POWER | if on { POWER_ON } else { 0 },
        );
    }
    set_text(button, if on { "An" } else { "Aus" });
    unsafe { InvalidateRect(button, null(), 0) };
}

pub fn as_colorref(color: Color) -> u32 {
    u32::from_le_bytes([color.red, color.green, color.blue, 0])
}

pub fn draw_panel(dc: HDC, left: i32, top: i32, width: i32, height: i32) {
    rounded(
        dc,
        &RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        },
        PANEL,
        BORDER,
        14,
    );
}

pub fn draw_divider(dc: HDC, left: i32, top: i32, width: i32) {
    let rect = RECT {
        left,
        top,
        right: left + width,
        bottom: top + 1,
    };
    unsafe {
        let old_color = SetDCBrushColor(dc, BORDER);
        FillRect(dc, &rect, GetStockObject(DC_BRUSH));
        SetDCBrushColor(dc, old_color);
    }
}

pub fn draw_controller_icon(dc: HDC, x: i32, y: i32, size: i32) {
    let rect = |left, top, right, bottom| RECT {
        left: x + left * size / 40,
        top: y + top * size / 40,
        right: x + right * size / 40,
        bottom: y + bottom * size / 40,
    };
    rounded(dc, &rect(0, 0, 40, 40), ACCENT_SURFACE, rgb(0x58446F), 10);
    rounded(dc, &rect(7, 11, 33, 29), PANEL, ACCENT, 5);
    for left in [11, 18, 25] {
        rounded(dc, &rect(left, 18, left + 4, 23), ACCENT, ACCENT, 2);
    }
}

pub fn mark_panel(control: HWND) {
    add_tag(control, IN_PANEL);
}

pub fn mark_accent(control: HWND) {
    add_tag(control, ACCENT_LABEL);
}

pub fn align_button_left(control: HWND) {
    add_tag(control, LEFT_ALIGNED);
}

pub fn set_primary(control: HWND, primary: bool) {
    unsafe {
        let tag = GetWindowLongPtrW(control, GWLP_USERDATA);
        let tag = if primary {
            tag | PRIMARY
        } else {
            tag & !PRIMARY
        };
        SetWindowLongPtrW(control, GWLP_USERDATA, tag);
    }
}

fn add_tag(control: HWND, tag: isize) {
    unsafe {
        let current = GetWindowLongPtrW(control, GWLP_USERDATA);
        SetWindowLongPtrW(control, GWLP_USERDATA, current | tag);
    }
}

pub fn draw_button(theme: &Theme, item: &DRAWITEMSTRUCT) {
    let tag = unsafe { GetWindowLongPtrW(item.hwndItem, GWLP_USERDATA) };
    let disabled = item.itemState & ODS_DISABLED != 0;
    let pressed = item.itemState & ODS_SELECTED != 0;
    let primary = tag & PRIMARY != 0;
    let swatch = tag & SWATCH != 0;
    let power = tag & POWER != 0;
    let on = tag & POWER_ON != 0;
    let background = if tag & IN_PANEL != 0 {
        theme.panel
    } else {
        theme.background
    };
    unsafe { FillRect(item.hDC, &item.rcItem, background) };
    let fill = if disabled {
        PANEL
    } else if primary {
        if pressed { rgb(0xAE8CE9) } else { ACCENT }
    } else if pressed {
        CONTROL_EDGE
    } else if on {
        ACCENT_SURFACE
    } else {
        INPUT
    };
    let focused = item.itemState & ODS_FOCUS != 0;
    let edge = if disabled {
        BORDER
    } else if focused {
        TEXT
    } else if primary {
        ACCENT
    } else {
        CONTROL_EDGE
    };
    rounded(item.hDC, &item.rcItem, fill, edge, 9);
    let mut rect = item.rcItem;
    let mut flags = DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX;
    if swatch {
        let top = (rect.top + rect.bottom) / 2 - 8;
        let sample = RECT {
            left: rect.left + 10,
            right: rect.left + 26,
            top,
            bottom: top + 16,
        };
        rounded(item.hDC, &sample, (tag as u32) & 0x00ff_ffff, MUTED, 5);
        rect.left += 36;
        flags = DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX;
    } else if power {
        let mid = (rect.top + rect.bottom) / 2;
        let left = (rect.left + rect.right) / 2 - 17;
        let dot = RECT {
            left,
            top: mid - 4,
            right: left + 8,
            bottom: mid + 4,
        };
        let ink = if on { ACCENT } else { MUTED };
        rounded(item.hDC, &dot, if on { ink } else { fill }, ink, 8);
        rect.left = left + 15;
        flags = DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX;
    } else if tag & LEFT_ALIGNED != 0 {
        rect.left += 20;
        flags = DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX;
    }
    let text = wide(&get_text(item.hwndItem));
    unsafe {
        let font = SendMessageW(item.hwndItem, WM_GETFONT, 0, 0) as HFONT;
        let old_font = SelectObject(item.hDC, if font.is_null() { theme.normal } else { font });
        let old_mode = SetBkMode(item.hDC, TRANSPARENT as i32);
        let old_color = SetTextColor(
            item.hDC,
            if disabled || (power && !on) {
                MUTED
            } else if primary {
                BACKGROUND
            } else if on {
                ACCENT
            } else {
                TEXT
            },
        );
        DrawTextW(item.hDC, text.as_ptr(), -1, &mut rect, flags);
        SetTextColor(item.hDC, old_color);
        SetBkMode(item.hDC, old_mode);
        SelectObject(item.hDC, old_font);
    }
}

pub(super) fn rounded(dc: HDC, rect: &RECT, fill: u32, edge: u32, radius: i32) {
    unsafe {
        let previous_brush = SelectObject(dc, GetStockObject(DC_BRUSH));
        let previous_pen = SelectObject(dc, GetStockObject(DC_PEN));
        let previous_fill = SetDCBrushColor(dc, fill);
        let previous_edge = SetDCPenColor(dc, edge);
        RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        );
        SetDCPenColor(dc, previous_edge);
        SetDCBrushColor(dc, previous_fill);
        SelectObject(dc, previous_pen);
        SelectObject(dc, previous_brush);
    }
}
