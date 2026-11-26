use std::{
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, SIZE},
        Graphics::Gdi::{BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW},
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
            Threading::GetCurrentThreadId,
        },
        UI::{
            Shell::{Common::COMDLG_FILTERSPEC, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, FOLDERID_Downloads, SHFILEOPSTRUCTW, SHFileOperationW, FOS_ALLOWMULTISELECT, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, IShellItemImageFactory, KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN_FILESYSPATH, SIIGBF_THUMBNAILONLY, ShellExecuteW},
            WindowsAndMessaging::{EnumThreadWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_SHOWNORMAL, WS_EX_TOOLWINDOW},
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR, w},
};

pub fn window_occluded() -> bool {
    unsafe extern "system" fn find_main(window: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            if !tool && IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() {
                *(out.0 as *mut HWND) = window;
                return false.into();
            }
            true.into()
        }
    }
    unsafe {
        let mut ours = HWND::default();
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(find_main), LPARAM(&mut ours as *mut HWND as isize));
        if ours.is_invalid() {
            return false;
        }
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == ours {
            return false;
        }
        let mut fg_pid = 0;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == 0 || fg_pid == std::process::id() {
            return false;
        }
        let (mut our_rect, mut fg_rect) = (RECT::default(), RECT::default());
        if GetWindowRect(ours, &mut our_rect).is_err() || GetWindowRect(fg, &mut fg_rect).is_err() {
            return false;
        }
        rect_covered_by([our_rect.left, our_rect.top, our_rect.right, our_rect.bottom], [fg_rect.left, fg_rect.top, fg_rect.right, fg_rect.bottom])
    }
}

fn rect_covered_by(ours: [i32; 4], fg: [i32; 4]) -> bool {
    const DWM_BORDER: i32 = 8;
    ours[2] > ours[0] && ours[3] > ours[1] && fg[0] <= ours[0] + DWM_BORDER && fg[1] <= ours[1] + DWM_BORDER && fg[2] >= ours[2] - DWM_BORDER && fg[3] >= ours[3] - DWM_BORDER
}

unsafe fn owned(text: PWSTR) -> Option<String> {
    unsafe {
        let string = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as _));
        string
    }
}

pub fn test_home() -> Option<PathBuf> {
    std::env::var_os("KALEIDO_SUITE_DATA").map(PathBuf::from)
}

pub fn downloads() -> PathBuf {
    if let Some(home) = test_home() {
        return home.join("Downloads");
    }
    let known = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok().and_then(|path| owned(path)) };
    known.map_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads"), PathBuf::from)
}

pub fn settings_file() -> PathBuf {
    if let Some(home) = test_home() {
        return home.join("settings.txt");
    }
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Kaleido Suite").join("settings.txt")
}

/// Where projects are kept: a file each, beside the settings.
pub fn projects_folder() -> PathBuf {
    settings_file().parent().map_or_else(|| PathBuf::from("Projects"), |folder| folder.join("Projects"))
}

/// Moves a file to the Recycle Bin, and says whether it went. Where there is no
/// bin (a network drive, a file too large for it) Windows asks the user itself
/// before it deletes for good.
pub fn recycle(path: &Path) -> bool {
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_WANTNUKEWARNING;
    let mut job = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()), fFlags: flags.0 as u16, ..Default::default() };
    unsafe { SHFileOperationW(&mut job) == 0 && !job.fAnyOperationsAborted.as_bool() && !path.exists() }
}

pub fn pick_folder(start: &Path) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS).ok()?;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(None).ok()?;
        owned(dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?).map(PathBuf::from)
    }
}

pub fn pick_media_files() -> Vec<PathBuf> {
    unsafe {
        let Ok(dialog) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_ALLOWMULTISELECT);
        }
        let kinds = [
            COMDLG_FILTERSPEC { pszName: w!("Media (Video, Photo, Audio)"), pszSpec: w!("*.mp4;*.mov;*.mkv;*.avi;*.wmv;*.m4v;*.mts;*.m2ts;*.ts;*.mxf;*.webm;*.flv;*.mpg;*.mpeg;*.ogv;*.3gp;*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.wav;*.mp3;*.m4a;*.aac;*.flac;*.ogg;*.opus;*.aif;*.aiff;*.wma") },
            COMDLG_FILTERSPEC { pszName: w!("Videos"), pszSpec: w!("*.mp4;*.mov;*.mkv;*.avi;*.wmv") },
            COMDLG_FILTERSPEC { pszName: w!("Photos"), pszSpec: w!("*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp") },
            COMDLG_FILTERSPEC { pszName: w!("Audio"), pszSpec: w!("*.wav;*.mp3;*.m4a;*.aac;*.flac;*.ogg;*.opus;*.aif;*.aiff;*.wma") },
        ];
        let _ = dialog.SetFileTypes(&kinds);
        if dialog.Show(None).is_err() {
            return Vec::new();
        }
        let Ok(results) = dialog.GetResults() else { return Vec::new() };
        let count = results.GetCount().unwrap_or(0);
        (0..count).filter_map(|i| results.GetItemAt(i).ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok().and_then(|path| owned(path))).map(PathBuf::from).collect()
    }
}

/// Asks for one photo.
pub fn pick_photo() -> Option<PathBuf> {
    unsafe {
        let dialog = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let kinds = [COMDLG_FILTERSPEC { pszName: w!("Photos"), pszSpec: w!("*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tif;*.tiff;*.heic") }];
        let _ = dialog.SetFileTypes(&kinds);
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        item.GetDisplayName(SIGDN_FILESYSPATH).ok().and_then(|path| owned(path)).map(PathBuf::from)
    }
}

/// Asks for a colour look-up table file.
pub fn pick_lut() -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let _ = dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Look-up tables (.cube, .3dl, .csp, .spi3d, .spi1d)"), pszSpec: w!("*.cube;*.3dl;*.csp;*.spi3d;*.spi1d") }]);
        dialog.Show(None).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        owned(path).map(PathBuf::from)
    }
}

pub fn open(path: &Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}

pub fn reveal(path: &Path) {
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

pub fn thumbnail(path: &Path, width: i32, height: i32) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: width, cy: height }, SIIGBF_THUMBNAILONLY).ok()?;
        let mut shape = BITMAP::default();
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut shape as *mut _ as _));
        let (w, h) = (shape.bmWidth, shape.bmHeight);
        let mut top_down_bgra = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut pixels = vec![0u8; (w.max(0) * h.max(0) * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let rows = GetDIBits(dc, bitmap, 0, h as u32, Some(pixels.as_mut_ptr() as _), &mut top_down_bgra, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        (w > 0 && rows == h).then_some((w as usize, h as usize, pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_covered_by_detects_fullscreen_and_border_tolerance() {
        assert!(rect_covered_by([100, 100, 1500, 900], [0, 0, 1920, 1080]));
        assert!(rect_covered_by([-8, -8, 1928, 1088], [0, 0, 1920, 1080]));
        assert!(!rect_covered_by([1920, 0, 3840, 1080], [0, 0, 1920, 1080]));
        assert!(!rect_covered_by([0, 0, 1920, 1080], [100, 100, 1800, 900]));
    }
}
