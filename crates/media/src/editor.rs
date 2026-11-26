//! The window a plugin draws its own interface into.
use std::{collections::HashSet, sync::Mutex};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            AdjustWindowRectEx, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos, ShowWindow,
            WM_CLOSE, WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WINDOW_STYLE,
        },
    },
    core::{HSTRING, w},
};

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

static CLOSED: Mutex<Option<HashSet<isize>>> = Mutex::new(None);

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        if let Ok(mut closed) = CLOSED.lock() {
            closed.get_or_insert_with(HashSet::new).insert(window.0 as isize);
        }
        unsafe {
            let _ = ShowWindow(window, SW_HIDE);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// A top-level window holding a plugin's interface; closing it hides it, and `closed`
/// says so, so the plugin can let go of it first.
pub struct EditorWindow {
    window: HWND,
}

impl EditorWindow {
    /// Opens a window titled `title` whose inside is `width` × `height`.
    pub fn new(title: &str, width: u32, height: u32) -> Result<EditorWindow, String> {
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| e.message())?;
            let class = WNDCLASSW { style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(window_proc), hInstance: instance.into(), lpszClassName: w!("KaleidoSuitePluginWindow"), ..Default::default() };
            RegisterClassW(&class);
            let (w, h) = outer(width, height);
            let window = CreateWindowExW(WS_EX_APPWINDOW, w!("KaleidoSuitePluginWindow"), &HSTRING::from(title), STYLE, CW_USEDEFAULT, CW_USEDEFAULT, w, h, None, None, Some(instance.into()), None).map_err(|e| e.message())?;
            Ok(EditorWindow { window })
        }
    }

    pub fn handle(&self) -> HWND {
        self.window
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOW);
        }
    }

    /// Makes the inside of the window `width` × `height`.
    pub fn resize(&self, width: u32, height: u32) {
        resize(self.window, width, height);
    }

    /// Whether its user closed it.
    pub fn closed(&self) -> bool {
        CLOSED.lock().ok().and_then(|c| c.as_ref().map(|set| set.contains(&(self.window.0 as isize)))).unwrap_or(false)
    }
}

fn outer(width: u32, height: u32) -> (i32, i32) {
    let mut rect = RECT { left: 0, top: 0, right: width.max(64) as i32, bottom: height.max(32) as i32 };
    unsafe {
        let _ = AdjustWindowRectEx(&mut rect, STYLE, false, WS_EX_APPWINDOW);
    }
    (rect.right - rect.left, rect.bottom - rect.top)
}

/// Makes the inside of `window` `width` × `height`.
pub fn resize(window: HWND, width: u32, height: u32) {
    let (w, h) = outer(width, height);
    unsafe {
        let _ = SetWindowPos(window, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER);
    }
}

impl Drop for EditorWindow {
    fn drop(&mut self) {
        if let Ok(mut closed) = CLOSED.lock()
            && let Some(set) = closed.as_mut()
        {
            set.remove(&(self.window.0 as isize));
        }
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}
