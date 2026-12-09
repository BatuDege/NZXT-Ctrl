use super::native::{self, Layout, Theme, as_colorref, get_text, set_text};
use crate::lighting::Color;
use std::cell::{Cell, OnceCell};
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT, ODS_FOCUS, ODS_SELECTED};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const FIELD: i32 = 10;
const HUE: i32 = 11;
const HEX: i32 = 12;
const FIRST_PRESET: i32 = 20;
const PRESETS: [(&str, u32); 8] = [
    ("Koralle", 0xff596c),
    ("Orange", 0xff994d),
    ("Gold", 0xffd24d),
    ("Mint", 0x4fe0a8),
    ("Cyan", 0x4dd7ff),
    ("Blau", 0x648aff),
    ("Violett", 0xbb83ff),
    ("Weiß", 0xffffff),
];

fn rgb(hex: u32) -> Color {
    Color {
        red: (hex >> 16) as u8,
        green: (hex >> 8) as u8,
        blue: hex as u8,
    }
}

fn hex_text(c: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", c.red, c.green, c.blue)
}

fn parse_hex(text: &str) -> Option<Color> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() != 6 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().map(rgb)
}

#[derive(Clone, Copy, Default)]
struct Hsv {
    hue: f32,
    saturation: f32,
    value: f32,
}

impl Hsv {
    fn from_color(color: Color, previous_hue: f32) -> Self {
        let [r, g, b] = [color.red, color.green, color.blue].map(|c| f32::from(c) / 255.);
        let value = r.max(g).max(b);
        let delta = value - r.min(g).min(b);
        let hue = if delta == 0. {
            previous_hue
        } else if value == r {
            ((g - b) / delta).rem_euclid(6.) / 6.
        } else if value == g {
            ((b - r) / delta + 2.) / 6.
        } else {
            ((r - g) / delta + 4.) / 6.
        };
        Self {
            hue,
            saturation: if value == 0. { 0. } else { delta / value },
            value,
        }
    }

    fn color(self) -> Color {
        let channel = |offset: f32| {
            let k = (offset + self.hue * 6.) % 6.;
            let factor = k.min(4. - k).clamp(0., 1.);
            (255. * self.value * (1. - self.saturation * factor)).round() as u8
        };
        Color {
            red: channel(5.),
            green: channel(3.),
            blue: channel(1.),
        }
    }
}

struct Controls {
    field: HWND,
    hue: HWND,
    hex: HWND,
    label: HWND,
    accept: HWND,
    palette: Vec<HWND>,
}

struct Picker<'a> {
    theme: &'a Theme,
    target: &'a str,
    detail: &'a str,
    hsv: Cell<Hsv>,
    valid: Cell<bool>,
    updating: Cell<bool>,
    controls: OnceCell<Controls>,
    init_error: Cell<Option<io::Error>>,
}

const SCOPE_HEIGHT: i32 = 52;
const PREVIEW: RECT = RECT {
    left: 178,
    top: 232 + SCOPE_HEIGHT,
    right: 318,
    bottom: 260 + SCOPE_HEIGHT,
};

impl Picker<'_> {
    fn init(&self, dialog: HWND) -> io::Result<()> {
        set_text(dialog, "Farbe wählen");
        unsafe {
            let dark = 1_i32;
            DwmSetWindowAttribute(
                dialog,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&raw const dark).cast(),
                4,
            );
            let mut size = RECT {
                right: 336,
                bottom: 328 + SCOPE_HEIGHT,
                ..Default::default()
            };
            AdjustWindowRectEx(
                &mut size,
                GetWindowLongW(dialog, GWL_STYLE) as u32,
                0,
                GetWindowLongW(dialog, GWL_EXSTYLE) as u32,
            );
            let owner = GetWindow(dialog, GW_OWNER);
            let mut bounds = RECT::default();
            GetWindowRect(owner, &mut bounds);
            let (width, height) = (size.right - size.left, size.bottom - size.top);
            let mut x = (bounds.left + bounds.right - width) / 2;
            let mut y = (bounds.top + bounds.bottom - height) / 2;
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(
                MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) != 0
            {
                let area = monitor.rcWork;
                x = x.min(area.right - width).max(area.left);
                y = y.min(area.bottom - height).max(area.top);
            }
            SetWindowPos(
                dialog,
                null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let field = gradient_control(dialog, FIELD, "Sättigung und Helligkeit", 18, 262)?;
        let hue = gradient_control(dialog, HUE, "Farbton", 292, 26)?;
        let mut layout = Layout::new(dialog, false);
        layout.label(self.target, [18, 11, 300, 26], self.theme.heading)?;
        layout.label(self.detail, [18, 39, 300, 20], self.theme.small)?;
        layout.label(
            "Palette",
            [18, 155 + SCOPE_HEIGHT, 194, 18],
            self.theme.small,
        )?;
        let mut palette = Vec::new();
        for (i, (name, _)) in PRESETS.iter().enumerate() {
            let chip = layout.button(
                name,
                [18 + i as i32 * 38, 177 + SCOPE_HEIGHT, 34, 24],
                self.theme.normal,
                false,
            )?;
            unsafe { SetWindowLongPtrW(chip, GWLP_ID, (FIRST_PRESET + i as i32) as isize) };
            palette.push(chip);
        }
        let label = layout.label(
            "Hex-Wert",
            [18, 211 + SCOPE_HEIGHT, 156, 18],
            self.theme.small,
        )?;
        layout.label(
            "Vorschau",
            [178, 211 + SCOPE_HEIGHT, 140, 18],
            self.theme.small,
        )?;
        let hex = layout.edit(
            &hex_text(self.hsv.get().color()),
            [18, PREVIEW.top, 144, 28],
            self.theme.normal,
            false,
        )?;
        let cancel = layout.button(
            "Abbrechen",
            [76, 279 + SCOPE_HEIGHT, 111, 32],
            self.theme.normal,
            false,
        )?;
        let accept = layout.button(
            "Übernehmen",
            [196, 279 + SCOPE_HEIGHT, 122, 32],
            self.theme.normal,
            true,
        )?;
        unsafe {
            SetWindowLongPtrW(hex, GWLP_ID, HEX as isize);
            SendMessageW(hex, EM_SETLIMITTEXT, 7, 0);
            SetWindowLongPtrW(cancel, GWLP_ID, IDCANCEL as isize);
            SetWindowLongPtrW(accept, GWLP_ID, IDOK as isize);
            SendMessageW(dialog, DM_SETDEFID, IDOK as usize, 0);
        }
        self.controls.get_or_init(|| Controls {
            field,
            hue,
            hex,
            label,
            accept,
            palette,
        });
        Ok(())
    }

    fn update(&self, dialog: HWND, hsv: Option<Hsv>, update_text: bool) {
        let Some(controls) = self.controls.get() else {
            return;
        };
        let valid = hsv.is_some();
        if self.valid.replace(valid) != valid {
            set_text(
                controls.label,
                if valid {
                    "Hex-Wert"
                } else {
                    "Hex-Wert · 6 Stellen"
                },
            );
            unsafe { EnableWindow(controls.accept, valid.into()) };
        }
        if let Some(hsv) = hsv {
            self.hsv.set(hsv);
            if update_text {
                self.updating.set(true);
                set_text(controls.hex, &hex_text(hsv.color()));
                self.updating.set(false);
            }
        }
        unsafe {
            InvalidateRect(dialog, &PREVIEW, 0);
            for &hwnd in controls
                .palette
                .iter()
                .chain([&controls.field, &controls.hue])
            {
                InvalidateRect(hwnd, null(), 0);
            }
        }
    }
}

// DialogBox expects a DWORD-aligned header followed by three zero-terminated
// UTF-16 fields (menu, window class and title). Children are created at init.
#[repr(C, align(4))]
struct Template {
    dialog: DLGTEMPLATE,
    fields: [u16; 3],
}

pub(super) fn pick(
    owner: HWND,
    theme: &Theme,
    initial: Color,
    target: &str,
    detail: &str,
) -> io::Result<Option<Color>> {
    let instance = unsafe { GetModuleHandleW(null()) };
    let class_name = w!("NzxtCtrlColorGradient");
    unsafe {
        if GetClassInfoW(instance, class_name, &mut WNDCLASSW::default()) == 0 {
            let class = WNDCLASSW {
                lpfnWndProc: Some(gradient_proc),
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_CROSS),
                lpszClassName: class_name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    let state = Picker {
        theme,
        target,
        detail,
        hsv: Cell::new(Hsv::from_color(initial, 0.)),
        valid: Cell::new(true),
        updating: Cell::new(false),
        controls: OnceCell::new(),
        init_error: Cell::new(None),
    };
    let template = Template {
        dialog: DLGTEMPLATE {
            style: WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN | DS_MODALFRAME as u32,
            cx: 160,
            cy: 160,
            ..Default::default()
        },
        fields: [0; 3],
    };
    let result = unsafe {
        DialogBoxIndirectParamW(
            instance,
            &template.dialog,
            owner,
            Some(dialog_proc),
            (&raw const state) as isize,
        )
    };
    if let Some(error) = state.init_error.take() {
        return Err(error);
    }
    match result {
        -1 => Err(io::Error::last_os_error()),
        n if n == IDOK as isize => Ok(Some(state.hsv.get().color())),
        _ => Ok(None),
    }
}

unsafe extern "system" fn dialog_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    unsafe {
        if msg == WM_INITDIALOG {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lp);
        }
        let Some(state) = (GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Picker).as_ref()
        else {
            return 0;
        };
        match msg {
            WM_INITDIALOG => {
                if let Err(e) = state.init(dialog) {
                    state.init_error.set(Some(e));
                    EndDialog(dialog, IDCANCEL as isize);
                }
                1
            }
            WM_COMMAND => {
                let id = (wp & 0xffff) as i32;
                match id {
                    IDOK if state.valid.get() => {
                        EndDialog(dialog, IDOK as isize);
                    }
                    IDCANCEL => {
                        EndDialog(dialog, IDCANCEL as isize);
                    }
                    HEX if wp >> 16 == EN_CHANGE as usize && !state.updating.get() => {
                        let color = parse_hex(&get_text(lp as HWND));
                        state.update(
                            dialog,
                            color.map(|c| Hsv::from_color(c, state.hsv.get().hue)),
                            false,
                        );
                    }
                    _ if wp >> 16 == BN_CLICKED as usize => {
                        if let Some((_, value)) = PRESETS.get((id - FIRST_PRESET) as usize) {
                            state.update(
                                dialog,
                                Some(Hsv::from_color(rgb(*value), state.hsv.get().hue)),
                                true,
                            );
                        }
                    }
                    _ => {}
                }
                1
            }
            WM_CLOSE => {
                EndDialog(dialog, IDCANCEL as isize);
                1
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(dialog, &mut ps);
                state.theme.draw_background(dc, &ps.rcPaint);
                native::rounded(
                    dc,
                    &PREVIEW,
                    as_colorref(state.hsv.get().color()),
                    native::BORDER,
                    8,
                );
                EndPaint(dialog, &ps);
                1
            }
            WM_DRAWITEM => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                if let Some((_, value)) = PRESETS.get((item.CtlID as i32 - FIRST_PRESET) as usize) {
                    let color = rgb(*value);
                    FillRect(item.hDC, &item.rcItem, state.theme.background);
                    let selected = state.valid.get() && state.hsv.get().color() == color;
                    let focus = item.itemState & (ODS_FOCUS | ODS_SELECTED) != 0;
                    let mut tile = item.rcItem;
                    if selected || focus {
                        native::rounded(item.hDC, &tile, native::BACKGROUND, native::TEXT, 8);
                    }
                    InflateRect(&mut tile, -2, -2);
                    native::rounded(item.hDC, &tile, as_colorref(color), as_colorref(color), 6);
                    if selected {
                        let dot = RECT {
                            left: 14,
                            top: 9,
                            right: 20,
                            bottom: 15,
                        };
                        native::rounded(item.hDC, &dot, native::BACKGROUND, native::BACKGROUND, 6);
                    }
                } else {
                    native::draw_button(state.theme, item);
                }
                1
            }
            WM_CTLCOLORSTATIC => state.theme.label_colors(wp as _, lp as _),
            WM_CTLCOLOREDIT => state.theme.edit_colors(wp as _),
            _ => 0,
        }
    }
}

fn gradient_control(dialog: HWND, id: i32, name: &str, x: i32, width: i32) -> io::Result<HWND> {
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            w!("NzxtCtrlColorGradient"),
            native::wide(name).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            x,
            18 + SCOPE_HEIGHT,
            width,
            126,
            dialog,
            id as _,
            GetModuleHandleW(null()),
            null(),
        )
    };
    if hwnd.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(hwnd)
    }
}

unsafe extern "system" fn gradient_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let dialog = GetParent(hwnd);
        let Some(state) = (GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Picker).as_ref()
        else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        let hue_bar = GetDlgCtrlID(hwnd) == HUE;
        let mut hsv = state.hsv.get();
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        match msg {
            WM_GETDLGCODE => DLGC_WANTARROWS as isize,
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => {
                if msg == WM_LBUTTONDOWN {
                    SetFocus(hwnd);
                    SetCapture(hwnd);
                } else if GetCapture() != hwnd {
                    return 0;
                }
                let x = f32::from(lp as i16) / (rect.right - 1).max(1) as f32;
                let y = f32::from((lp >> 16) as i16) / (rect.bottom - 1).max(1) as f32;
                if hue_bar {
                    hsv.hue = y.clamp(0., 1.);
                } else {
                    hsv.saturation = x.clamp(0., 1.);
                    hsv.value = 1. - y.clamp(0., 1.);
                }
                state.update(dialog, Some(hsv), true);
                if msg == WM_LBUTTONUP {
                    ReleaseCapture();
                }
                0
            }
            WM_KEYDOWN => {
                match (hue_bar, wp as u16) {
                    (true, VK_UP | VK_LEFT) => hsv.hue = (hsv.hue - 1. / 180.).clamp(0., 1.),
                    (true, VK_DOWN | VK_RIGHT) => hsv.hue = (hsv.hue + 1. / 180.).clamp(0., 1.),
                    (false, VK_LEFT) => hsv.saturation = (hsv.saturation - 0.01).clamp(0., 1.),
                    (false, VK_RIGHT) => hsv.saturation = (hsv.saturation + 0.01).clamp(0., 1.),
                    (false, VK_UP) => hsv.value = (hsv.value + 0.01).clamp(0., 1.),
                    (false, VK_DOWN) => hsv.value = (hsv.value - 0.01).clamp(0., 1.),
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                state.update(dialog, Some(hsv), true);
                0
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                draw_gradient(dc, rect, hsv, hue_bar);
                if GetFocus() == hwnd {
                    DrawFocusRect(dc, &rect);
                }
                EndPaint(hwnd, &ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn draw_gradient(dc: HDC, rect: RECT, hsv: Hsv, hue_bar: bool) {
    let (width, height) = (rect.right, rect.bottom);
    if width < 2 || height < 2 {
        return;
    }
    // Match the client pixels so GDI never combines neighbouring gradient rows.
    let cols = if hue_bar { 1 } else { width as usize };
    let rows = height as usize;
    let mut pixels = Vec::with_capacity(cols * rows);
    for y in 0..rows {
        let fraction = y as f32 / (rows - 1) as f32;
        for x in 0..cols {
            let pixel = if hue_bar {
                Hsv {
                    hue: fraction,
                    saturation: 1.,
                    value: 1.,
                }
            } else {
                Hsv {
                    hue: hsv.hue,
                    saturation: x as f32 / (cols - 1) as f32,
                    value: 1. - fraction,
                }
            }
            .color();
            pixels.push([pixel.blue, pixel.green, pixel.red, 0]);
        }
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: cols as i32,
            biHeight: -(rows as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        StretchDIBits(
            dc,
            0,
            0,
            width,
            height,
            0,
            0,
            cols as i32,
            rows as i32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
    let marker = if hue_bar {
        let y = (hsv.hue * (height - 1) as f32).round() as i32;
        RECT {
            left: 0,
            right: width,
            top: y - 2,
            bottom: y + 3,
        }
    } else {
        let x = (hsv.saturation * (width - 1) as f32).round() as i32;
        let y = ((1. - hsv.value) * (height - 1) as f32).round() as i32;
        RECT {
            left: x - 5,
            right: x + 6,
            top: y - 5,
            bottom: y + 6,
        }
    };
    unsafe {
        let hollow = SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
        let original_pen = SelectObject(dc, GetStockObject(BLACK_PEN));
        let mut ring = marker;
        for pen in [BLACK_PEN, WHITE_PEN] {
            SelectObject(dc, GetStockObject(pen));
            if hue_bar {
                Rectangle(dc, ring.left, ring.top, ring.right, ring.bottom);
            } else {
                Ellipse(dc, ring.left, ring.top, ring.right, ring.bottom);
            }
            InflateRect(&mut ring, -1, -1);
        }
        SelectObject(dc, original_pen);
        SelectObject(dc, hollow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_accepts_exactly_six_digits_with_optional_hash() {
        assert_eq!(parse_hex("#Fe802b"), Some(rgb(0xfe802b)));
        assert_eq!(parse_hex("000000"), Some(Color::BLACK));
        for invalid in ["fff", "#1234567", "#FF00GG", "+12345", ""] {
            assert_eq!(parse_hex(invalid), None);
        }
    }

    #[test]
    fn picking_an_unchanged_color_preserves_rgb_and_neutral_hue() {
        for red in (0..=255).step_by(5) {
            for green in (0..=255).step_by(5) {
                for blue in [0, 1, 128, 254, 255] {
                    let color = Color { red, green, blue };
                    assert_eq!(Hsv::from_color(color, 0.6).color(), color);
                }
            }
        }
        assert_eq!(Hsv::from_color(rgb(0xababab), 0.6).hue, 0.6);
    }
}
