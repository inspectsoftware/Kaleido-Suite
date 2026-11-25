use eframe::egui::Context;
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    sync::{
        OnceLock,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM},
        System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

pub enum HostMsg {
    Paths(Vec<PathBuf>),
    Show,
    Quit,
}

const PATHS: usize = 0x4B53_0001;
const SHOW: u32 = WM_APP + 2;
const QUIT: u32 = WM_APP + 3;
const MAX_BYTES: usize = 64 * 1024;
const MAX_UNITS: usize = MAX_BYTES / 2;

static SINK: OnceLock<(Sender<HostMsg>, Context)> = OnceLock::new();

fn test_mode() -> bool {
    crate::win::test_home().is_some()
}

fn class() -> PCWSTR {
    if test_mode() { w!("KaleidoSuiteHostTest") } else { w!("KaleidoSuiteHost") }
}

fn mutex_name() -> PCWSTR {
    if test_mode() { w!("KaleidoSuiteTest") } else { w!("KaleidoSuite") }
}

fn payload(paths: &[PathBuf]) -> Vec<u16> {
    let mut units = Vec::new();
    for path in paths {
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if (units.len() + wide.len() + 1) * 2 > MAX_BYTES {
            break;
        }
        if !units.is_empty() {
            units.push(0);
        }
        units.extend(wide);
    }
    units
}

fn whole_paths_within_cap(units: &[u16]) -> &[u16] {
    if units.len() <= MAX_UNITS {
        return units;
    }
    units[..=MAX_UNITS].iter().rposition(|&unit| unit == 0).map_or(&[], |end| &units[..end])
}

fn decode(units: &[u16]) -> Vec<PathBuf> {
    whole_paths_within_cap(units).split(|&unit| unit == 0).filter(|path| !path.is_empty()).map(|path| PathBuf::from(OsString::from_wide(path))).collect()
}

pub fn hand_over_to_running(paths: &[PathBuf]) -> bool {
    unsafe {
        let _held_for_the_whole_run = CreateMutexW(None, true, mutex_name());
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return false;
        }
        let give_up = Instant::now() + Duration::from_secs(10);
        let running = loop {
            match FindWindowW(class(), None) {
                Ok(window) => break Some(window),
                Err(_) if Instant::now() > give_up => break None,
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        if let Some(window) = running {
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let units = payload(paths);
            let data = COPYDATASTRUCT { dwData: PATHS, cbData: (units.len() * 2) as u32, lpData: units.as_ptr() as _ };
            SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 2000, None);
        }
        true
    }
}

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let said = match message {
        WM_COPYDATA => {
            let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            if data.dwData != PATHS {
                return LRESULT(0);
            }
            let size = (data.cbData as usize).min(MAX_BYTES + 2);
            let bytes = if size == 0 || data.lpData.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(data.lpData as *const u8, size) } };
            let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
            HostMsg::Paths(decode(&units).into_iter().filter(|path| path.is_file()).collect())
        }
        SHOW => HostMsg::Show,
        QUIT => HostMsg::Quit,
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    };
    if let Some((tell, ctx)) = SINK.get() {
        let _ = tell.send(said);
        ctx.request_repaint();
    }
    LRESULT(1)
}

pub fn start(ctx: Context) -> Receiver<HostMsg> {
    let (tell, heard) = channel();
    let _ = SINK.set((tell, ctx));
    std::thread::Builder::new()
        .name("suite-host".into())
        .spawn(|| unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(handle), hInstance: instance.into(), lpszClassName: class(), ..Default::default() });
            let _window = CreateWindowExW(WINDOW_EX_STYLE(0), class(), w!("Kaleido Suite host"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance.into()), None);
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        })
        .expect("start the host window's thread");
    heard
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: [&str; 2] = ["C:\\Videos\\a b.mp4", "D:\\Ünïcode\\clip 2.png"];

    #[test]
    fn paths_handed_over_are_read_back() {
        let units: Vec<u16> = FIXTURE.join("\0").encode_utf16().collect();
        let paths: Vec<PathBuf> = FIXTURE.iter().map(PathBuf::from).collect();
        assert_eq!(decode(&units), paths);
        assert_eq!(payload(&paths), units);
        assert!(decode(&[]).is_empty());
    }

    #[test]
    fn a_hand_over_is_capped_at_64_kib() {
        let long = PathBuf::from(format!("C:\\{}.mp4", "x".repeat(250)));
        let units = payload(&vec![long.clone(); 300]);
        assert!(units.len() * 2 <= MAX_BYTES);
        let back = decode(&units);
        assert!(!back.is_empty() && back.len() < 300 && back.iter().all(|path| *path == long));

        let too_long: Vec<u16> = vec![long.as_os_str().encode_wide().collect::<Vec<u16>>(); 300].join(&0);
        assert_eq!(decode(&too_long), back);
    }

    #[test]
    fn a_batch_over_64_kib_keeps_the_whole_paths_that_fit() {
        let long = PathBuf::from(format!("C:\\{}.mp4", "x".repeat(1000)));
        let batch: Vec<u16> = vec![long.as_os_str().encode_wide().collect::<Vec<u16>>(); 64].join(&0);
        assert!(batch.len() * 2 > MAX_BYTES);
        let back = decode(&batch);
        assert_eq!(back.len(), MAX_UNITS / (long.as_os_str().len() + 1));
        assert!(back.iter().all(|path| *path == long));

        let exact: Vec<u16> = [vec![b'a' as u16; MAX_UNITS], vec![0, b'b' as u16]].concat();
        assert_eq!(decode(&exact), [PathBuf::from("a".repeat(MAX_UNITS))]);
    }
}
