//! Audio effects from CLAP plugins: finding them, reading their parameters, and
//! running a chain of them over the mix.
//!
//! The types below mirror the C structures of the CLAP 1.x ABI
//! (<https://github.com/free-audio/clap>), which plugins are built against.
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{HSTRING, s},
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClapVersion {
    pub major: u32,
    pub minor: u32,
    pub revision: u32,
}

const VERSION: ClapVersion = ClapVersion { major: 1, minor: 2, revision: 0 };

#[repr(C)]
pub struct ClapPluginEntry {
    pub clap_version: ClapVersion,
    pub init: unsafe extern "C" fn(plugin_path: *const c_char) -> bool,
    pub deinit: unsafe extern "C" fn(),
    pub get_factory: unsafe extern "C" fn(factory_id: *const c_char) -> *const c_void,
}

#[repr(C)]
pub struct ClapPluginFactory {
    pub get_plugin_count: unsafe extern "C" fn(factory: *const ClapPluginFactory) -> u32,
    pub get_plugin_descriptor: unsafe extern "C" fn(factory: *const ClapPluginFactory, index: u32) -> *const ClapPluginDescriptor,
    pub create_plugin: unsafe extern "C" fn(factory: *const ClapPluginFactory, host: *const ClapHost, plugin_id: *const c_char) -> *const ClapPlugin,
}

#[repr(C)]
pub struct ClapPluginDescriptor {
    pub clap_version: ClapVersion,
    pub id: *const c_char,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub manual_url: *const c_char,
    pub support_url: *const c_char,
    pub version: *const c_char,
    pub description: *const c_char,
    pub features: *const *const c_char,
}

#[repr(C)]
pub struct ClapHost {
    pub clap_version: ClapVersion,
    pub host_data: *mut c_void,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub version: *const c_char,
    pub get_extension: unsafe extern "C" fn(host: *const ClapHost, extension_id: *const c_char) -> *const c_void,
    pub request_restart: unsafe extern "C" fn(host: *const ClapHost),
    pub request_process: unsafe extern "C" fn(host: *const ClapHost),
    pub request_callback: unsafe extern "C" fn(host: *const ClapHost),
}

#[repr(C)]
pub struct ClapPlugin {
    pub desc: *const ClapPluginDescriptor,
    pub plugin_data: *mut c_void,
    pub init: unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool,
    pub destroy: unsafe extern "C" fn(plugin: *const ClapPlugin),
    pub activate: unsafe extern "C" fn(plugin: *const ClapPlugin, sample_rate: f64, min_frames: u32, max_frames: u32) -> bool,
    pub deactivate: unsafe extern "C" fn(plugin: *const ClapPlugin),
    pub start_processing: unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool,
    pub stop_processing: unsafe extern "C" fn(plugin: *const ClapPlugin),
    pub reset: unsafe extern "C" fn(plugin: *const ClapPlugin),
    pub process: unsafe extern "C" fn(plugin: *const ClapPlugin, process: *const ClapProcess) -> i32,
    pub get_extension: unsafe extern "C" fn(plugin: *const ClapPlugin, id: *const c_char) -> *const c_void,
    pub on_main_thread: unsafe extern "C" fn(plugin: *const ClapPlugin),
}

#[repr(C)]
pub struct ClapAudioBuffer {
    pub data32: *mut *mut f32,
    pub data64: *mut *mut f64,
    pub channel_count: u32,
    pub latency: u32,
    pub constant_mask: u64,
}

#[repr(C)]
pub struct ClapProcess {
    pub steady_time: i64,
    pub frames_count: u32,
    pub transport: *const c_void,
    pub audio_inputs: *const ClapAudioBuffer,
    pub audio_outputs: *mut ClapAudioBuffer,
    pub audio_inputs_count: u32,
    pub audio_outputs_count: u32,
    pub in_events: *const ClapInputEvents,
    pub out_events: *const ClapOutputEvents,
}

#[repr(C)]
pub struct ClapInputEvents {
    pub ctx: *mut c_void,
    pub size: unsafe extern "C" fn(list: *const ClapInputEvents) -> u32,
    pub get: unsafe extern "C" fn(list: *const ClapInputEvents, index: u32) -> *const ClapEventHeader,
}

#[repr(C)]
pub struct ClapOutputEvents {
    pub ctx: *mut c_void,
    pub try_push: unsafe extern "C" fn(list: *const ClapOutputEvents, event: *const ClapEventHeader) -> bool,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClapEventHeader {
    pub size: u32,
    pub time: u32,
    pub space_id: u16,
    pub kind: u16,
    pub flags: u32,
}

pub const EVENT_PARAM_VALUE: u16 = 5;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ClapEventParamValue {
    pub header: ClapEventHeader,
    pub param_id: u32,
    pub cookie: *mut c_void,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub value: f64,
}

#[repr(C)]
pub struct ClapPluginParams {
    pub count: unsafe extern "C" fn(plugin: *const ClapPlugin) -> u32,
    pub get_info: unsafe extern "C" fn(plugin: *const ClapPlugin, index: u32, info: *mut ClapParamInfo) -> bool,
    pub get_value: unsafe extern "C" fn(plugin: *const ClapPlugin, id: u32, value: *mut f64) -> bool,
    pub value_to_text: unsafe extern "C" fn(plugin: *const ClapPlugin, id: u32, value: f64, out: *mut c_char, capacity: u32) -> bool,
    pub text_to_value: unsafe extern "C" fn(plugin: *const ClapPlugin, id: u32, text: *const c_char, value: *mut f64) -> bool,
    pub flush: unsafe extern "C" fn(plugin: *const ClapPlugin, input: *const ClapInputEvents, output: *const ClapOutputEvents),
}

#[repr(C)]
pub struct ClapOStream {
    pub ctx: *mut c_void,
    pub write: unsafe extern "C" fn(stream: *const ClapOStream, buffer: *const c_void, size: u64) -> i64,
}

#[repr(C)]
pub struct ClapIStream {
    pub ctx: *mut c_void,
    pub read: unsafe extern "C" fn(stream: *const ClapIStream, buffer: *mut c_void, size: u64) -> i64,
}

#[repr(C)]
pub struct ClapPluginState {
    pub save: unsafe extern "C" fn(plugin: *const ClapPlugin, stream: *const ClapOStream) -> bool,
    pub load: unsafe extern "C" fn(plugin: *const ClapPlugin, stream: *const ClapIStream) -> bool,
}

#[repr(C)]
pub struct ClapWindow {
    pub api: *const c_char,
    pub handle: *mut c_void,
}

#[repr(C)]
pub struct ClapPluginGui {
    pub is_api_supported: unsafe extern "C" fn(plugin: *const ClapPlugin, api: *const c_char, floating: bool) -> bool,
    pub get_preferred_api: unsafe extern "C" fn(plugin: *const ClapPlugin, api: *mut *const c_char, floating: *mut bool) -> bool,
    pub create: unsafe extern "C" fn(plugin: *const ClapPlugin, api: *const c_char, floating: bool) -> bool,
    pub destroy: unsafe extern "C" fn(plugin: *const ClapPlugin),
    pub set_scale: unsafe extern "C" fn(plugin: *const ClapPlugin, scale: f64) -> bool,
    pub get_size: unsafe extern "C" fn(plugin: *const ClapPlugin, width: *mut u32, height: *mut u32) -> bool,
    pub can_resize: unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool,
    pub get_resize_hints: unsafe extern "C" fn(plugin: *const ClapPlugin, hints: *mut c_void) -> bool,
    pub adjust_size: unsafe extern "C" fn(plugin: *const ClapPlugin, width: *mut u32, height: *mut u32) -> bool,
    pub set_size: unsafe extern "C" fn(plugin: *const ClapPlugin, width: u32, height: u32) -> bool,
    pub set_parent: unsafe extern "C" fn(plugin: *const ClapPlugin, window: *const ClapWindow) -> bool,
    pub set_transient: unsafe extern "C" fn(plugin: *const ClapPlugin, window: *const ClapWindow) -> bool,
    pub suggest_title: unsafe extern "C" fn(plugin: *const ClapPlugin, title: *const c_char),
    pub show: unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool,
    pub hide: unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool,
}

#[repr(C)]
pub struct ClapHostGui {
    pub resize_hints_changed: unsafe extern "C" fn(host: *const ClapHost),
    pub request_resize: unsafe extern "C" fn(host: *const ClapHost, width: u32, height: u32) -> bool,
    pub request_show: unsafe extern "C" fn(host: *const ClapHost) -> bool,
    pub request_hide: unsafe extern "C" fn(host: *const ClapHost) -> bool,
    pub closed: unsafe extern "C" fn(host: *const ClapHost, was_destroyed: bool),
}

#[repr(C)]
pub struct ClapHostTimerSupport {
    pub register_timer: unsafe extern "C" fn(host: *const ClapHost, period_ms: u32, timer_id: *mut u32) -> bool,
    pub unregister_timer: unsafe extern "C" fn(host: *const ClapHost, timer_id: u32) -> bool,
}

#[repr(C)]
pub struct ClapPluginTimerSupport {
    pub on_timer: unsafe extern "C" fn(plugin: *const ClapPlugin, timer_id: u32),
}

pub const PARAM_IS_HIDDEN: u32 = 1 << 4;
pub const PARAM_IS_READONLY: u32 = 1 << 5;

#[repr(C)]
pub struct ClapParamInfo {
    pub id: u32,
    pub flags: u32,
    pub cookie: *mut c_void,
    pub name: [c_char; 256],
    pub module: [c_char; 1024],
    pub min_value: f64,
    pub max_value: f64,
    pub default_value: f64,
}

/// One parameter of a plugin as the mixer shows it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Param {
    pub id: u32,
    pub name: String,
    pub min: f64,
    pub max: f64,
    pub value: f64,
}

/// The kind of plugin a file holds.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum PluginFormat {
    #[default]
    Clap,
    Vst3,
}

impl PluginFormat {
    /// The format of the plugin file (or VST3 bundle) at `path`, by its extension.
    pub fn of(path: &Path) -> Option<PluginFormat> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "clap" => Some(PluginFormat::Clap),
            "vst3" => Some(PluginFormat::Vst3),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PluginFormat::Clap => "CLAP",
            PluginFormat::Vst3 => "VST3",
        }
    }
}

/// A parameter's value at a moment: of the timeline for an audio plugin, of the clip's
/// source for a video effect, in seconds.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParamKey {
    pub at: f64,
    pub id: u32,
    pub value: f64,
}

/// Parameter `id`'s value at `at`: between its keys in `keys`, held before the first
/// and after the last, or `otherwise` when it has none.
pub fn value_at(keys: &[ParamKey], id: u32, at: f64, otherwise: f64) -> f64 {
    let mut own = keys.iter().filter(|k| k.id == id).peekable();
    if own.peek().is_none() {
        return otherwise;
    }
    let (mut before, mut after): (Option<&ParamKey>, Option<&ParamKey>) = (None, None);
    for key in own {
        if key.at <= at && before.is_none_or(|b| key.at >= b.at) {
            before = Some(key);
        }
        if key.at > at && after.is_none_or(|a| key.at < a.at) {
            after = Some(key);
        }
    }
    match (before, after) {
        (Some(b), Some(a)) => b.value + (a.value - b.value) * (at - b.at) / (a.at - b.at).max(1e-9),
        (Some(k), None) | (None, Some(k)) => k.value,
        (None, None) => otherwise,
    }
}

/// Keys `keys` with a key for `id` at `at` (within `near` of one there) set to
/// `value`, or taken away when `remove`.
pub fn set_key(keys: &mut Vec<ParamKey>, id: u32, at: f64, value: f64, near: f64, remove: bool) {
    let found = keys.iter().position(|k| k.id == id && (k.at - at).abs() <= near);
    match (found, remove) {
        (Some(i), true) => {
            keys.remove(i);
        }
        (Some(i), false) => keys[i].value = value,
        (None, false) => keys.push(ParamKey { at, id, value }),
        (None, true) => {}
    }
    keys.sort_by(|a, b| a.at.total_cmp(&b.at));
}

/// A plugin in a chain: its file and format, which of the file's plugins it is, its
/// name, the parameters set on it (and their keys over the timeline), and what it saved
/// of itself when its window closed.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PluginSlot {
    pub path: PathBuf,
    pub format: PluginFormat,
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub params: Vec<Param>,
    #[serde(with = "base64")]
    pub state: Option<Vec<u8>>,
    pub keys: Vec<ParamKey>,
}

impl Default for PluginSlot {
    fn default() -> Self {
        Self { path: PathBuf::new(), format: PluginFormat::Clap, id: String::new(), name: String::new(), enabled: true, params: Vec::new(), state: None, keys: Vec::new() }
    }
}

impl PluginSlot {
    /// Whether `other` is this slot with only its parameter values changed.
    pub fn same_but_values(&self, other: &PluginSlot) -> bool {
        (&self.path, self.format, &self.id, self.enabled, &self.state) == (&other.path, other.format, &other.id, other.enabled, &other.state)
            && self.params.iter().map(|p| p.id).eq(other.params.iter().map(|p| p.id))
    }
}

/// A plugin's saved state in a project file, as base64 text.
mod base64 {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
            for i in 0..4 {
                out.push(if i <= chunk.len() { DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
            }
        }
        out
    }

    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let values: Vec<u32> = text.bytes().filter(|b| *b != b'=').map(|b| DIGITS.iter().position(|d| *d == b).map(|i| i as u32)).collect::<Option<_>>()?;
        let mut out = Vec::with_capacity(values.len() * 3 / 4);
        for chunk in values.chunks(4) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, v)| n | v << (18 - 6 * i));
            for i in 0..chunk.len().saturating_sub(1) {
                out.push((n >> (16 - 8 * i)) as u8);
            }
        }
        Some(out)
    }

    pub fn serialize<S: serde::Serializer>(bytes: &Option<Vec<u8>>, to: S) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(b) => to.serialize_some(&encode(b)),
            None => to.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Vec<u8>>, D::Error> {
        let text: Option<String> = serde::Deserialize::deserialize(from)?;
        Ok(text.and_then(|t| decode(&t)))
    }
}

/// An audio effect from a plugin of any format, processing stereo sound at the rate it
/// was made at.
pub trait Effect {
    /// Its parameters a user may set, at their values now.
    fn params(&self) -> Vec<Param>;
    /// Sets parameter `id` to `value` from the next block on.
    fn set(&mut self, id: u32, value: f64);
    /// Runs it over `sound`, in place, a block at a time.
    fn process(&mut self, sound: &mut [[f32; 2]]);
    /// Forgets the sound it was given before, as after a jump.
    fn reset(&mut self);
    /// What it keeps of itself beyond its parameters, to give back to `load_state`.
    fn save_state(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn load_state(&mut self, _state: &[u8]) -> bool {
        false
    }
    /// Opens its own interface in a window titled `title`.
    fn open_editor(&mut self, _title: &str) -> Result<(), String> {
        Err("This plugin has no window of its own".to_owned())
    }
    /// Whether its window is gone or its user closed it.
    fn editor_closed(&self) -> bool {
        true
    }
    fn close_editor(&mut self) {}
    /// Lets its window do what it asked to do on the main thread.
    fn idle(&mut self) {}
}

/// Makes the effect `id` of the `format` file at `path`.
pub fn open(format: PluginFormat, path: &Path, id: &str, rate: f64) -> Result<Box<dyn Effect>, String> {
    Ok(match format {
        PluginFormat::Clap => Box::new(Plugin::open(path, id, rate)?),
        PluginFormat::Vst3 => Box::new(crate::vst3::Vst3::open(path, id, rate)?),
    })
}

/// Where Windows keeps CLAP and VST3 plugins for everyone and for the user.
pub fn folders() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for kind in ["CLAP", "VST3"] {
        if let Some(root) = std::env::var_os("CommonProgramFiles") {
            found.push(PathBuf::from(root).join(kind));
        }
        if let Some(root) = std::env::var_os("LOCALAPPDATA") {
            found.push(PathBuf::from(root).join("Programs").join("Common").join(kind));
        }
    }
    found
}

/// Every `.clap` file and `.vst3` file or bundle in `folders`, a few levels down, by
/// name.
pub fn installed(folders: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if PluginFormat::of(&path).is_some() {
                out.push(path);
            } else if path.is_dir() && depth < 3 {
                walk(&path, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    for folder in folders {
        walk(folder, 0, &mut out);
    }
    out.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    out
}

struct Library {
    module: Option<HMODULE>,
    entry: *const ClapPluginEntry,
    users: usize,
}

unsafe impl Send for Library {}

static LIBRARIES: Mutex<Option<HashMap<PathBuf, Library>>> = Mutex::new(None);

/// The entry of the plugin file at `path`, loaded and initialised on first use.
fn entry_of(path: &Path) -> Result<*const ClapPluginEntry, String> {
    let mut all = LIBRARIES.lock().map_err(|_| "The plugin list is broken".to_owned())?;
    let all = all.get_or_insert_with(HashMap::new);
    if let Some(library) = all.get_mut(path) {
        library.users += 1;
        return Ok(library.entry);
    }
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    unsafe {
        let module = LoadLibraryW(&HSTRING::from(path.as_os_str())).map_err(|e| format!("Could not load {name}: {}", e.message()))?;
        let Some(found) = GetProcAddress(module, s!("clap_entry")) else {
            let _ = FreeLibrary(module);
            return Err(format!("{name} is not a CLAP plugin"));
        };
        let entry = found as *const ClapPluginEntry;
        let text = CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default();
        if !((*entry).init)(text.as_ptr()) {
            let _ = FreeLibrary(module);
            return Err(format!("{name} would not start"));
        }
        all.insert(path.to_path_buf(), Library { module: Some(module), entry, users: 1 });
        Ok(entry)
    }
}

fn release(path: &Path) {
    let Ok(mut all) = LIBRARIES.lock() else { return };
    let Some(all) = all.as_mut() else { return };
    let Some(library) = all.get_mut(path) else { return };
    library.users -= 1;
    if library.users == 0
        && let Some(library) = all.remove(path)
    {
        unsafe {
            ((*library.entry).deinit)();
            if let Some(module) = library.module {
                let _ = FreeLibrary(module);
            }
        }
    }
}

/// Registers an entry that is already in the process (a plugin built into a test)
/// under `path`, as if its file had been loaded.
pub fn register(path: &Path, entry: *const ClapPluginEntry) {
    if let Ok(mut all) = LIBRARIES.lock() {
        all.get_or_insert_with(HashMap::new).entry(path.to_path_buf()).or_insert(Library { module: None, entry, users: 1 });
    }
}

fn text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

fn factory(entry: *const ClapPluginEntry) -> Option<*const ClapPluginFactory> {
    let found = unsafe { ((*entry).get_factory)(c"clap.plugin-factory".as_ptr()) } as *const ClapPluginFactory;
    (!found.is_null()).then_some(found)
}

/// The effects in the plugin file at `path`: its format, and each one's id and name.
pub fn describe(path: &Path) -> Result<(PluginFormat, Vec<(String, String)>), String> {
    match PluginFormat::of(path) {
        Some(PluginFormat::Clap) => Ok((PluginFormat::Clap, describe_clap(path)?)),
        Some(PluginFormat::Vst3) => Ok((PluginFormat::Vst3, crate::vst3::describe(path)?)),
        None => Err("This is not a CLAP or VST3 plugin".to_owned()),
    }
}

fn describe_clap(path: &Path) -> Result<Vec<(String, String)>, String> {
    let entry = entry_of(path)?;
    let listed = factory(entry).map(|f| unsafe {
        (0..((*f).get_plugin_count)(f))
            .filter_map(|i| {
                let d = ((*f).get_plugin_descriptor)(f, i);
                (!d.is_null()).then(|| (text((*d).id), text((*d).name)))
            })
            .collect()
    });
    release(path);
    listed.ok_or_else(|| "The file holds no plugins".to_owned())
}

/// What the host keeps for one plugin's window: the window, the timers the plugin
/// asked for, and whether it asked to be called on the main thread.
#[derive(Default)]
struct HostState {
    window: std::sync::atomic::AtomicIsize,
    timers: Mutex<Vec<(u32, u32, std::time::Instant)>>,
    next_timer: std::sync::atomic::AtomicU32,
    callback: std::sync::atomic::AtomicBool,
}

unsafe fn host_state<'a>(host: *const ClapHost) -> &'a HostState {
    unsafe { &*((*host).host_data as *const HostState) }
}

unsafe extern "C" fn host_extension(_: *const ClapHost, id: *const c_char) -> *const c_void {
    match unsafe { CStr::from_ptr(id) }.to_bytes() {
        b"clap.gui" => (&HOST_GUI as *const ClapHostGui).cast(),
        b"clap.timer-support" => (&HOST_TIMERS as *const ClapHostTimerSupport).cast(),
        _ => std::ptr::null(),
    }
}

unsafe extern "C" fn no_request(_: *const ClapHost) {}

unsafe extern "C" fn request_callback(host: *const ClapHost) {
    unsafe { host_state(host) }.callback.store(true, std::sync::atomic::Ordering::Relaxed);
}

unsafe extern "C" fn hints_changed(_: *const ClapHost) {}

unsafe extern "C" fn request_resize(host: *const ClapHost, width: u32, height: u32) -> bool {
    let window = unsafe { host_state(host) }.window.load(std::sync::atomic::Ordering::Relaxed);
    if window != 0 {
        crate::editor::resize(windows::Win32::Foundation::HWND(window as *mut c_void), width, height);
    }
    window != 0
}

unsafe extern "C" fn request_yes(_: *const ClapHost) -> bool {
    true
}

unsafe extern "C" fn gui_closed(_: *const ClapHost, _: bool) {}

static HOST_GUI: ClapHostGui = ClapHostGui { resize_hints_changed: hints_changed, request_resize, request_show: request_yes, request_hide: request_yes, closed: gui_closed };

unsafe extern "C" fn register_timer(host: *const ClapHost, period: u32, id: *mut u32) -> bool {
    let state = unsafe { host_state(host) };
    let made = state.next_timer.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut timers) = state.timers.lock() {
        timers.push((made, period.max(10), std::time::Instant::now()));
    }
    unsafe { *id = made };
    true
}

unsafe extern "C" fn unregister_timer(host: *const ClapHost, id: u32) -> bool {
    if let Ok(mut timers) = unsafe { host_state(host) }.timers.lock() {
        timers.retain(|t| t.0 != id);
    }
    true
}

static HOST_TIMERS: ClapHostTimerSupport = ClapHostTimerSupport { register_timer, unregister_timer };

unsafe extern "C" fn stream_write(stream: *const ClapOStream, buffer: *const c_void, size: u64) -> i64 {
    let out = unsafe { &mut *((*stream).ctx as *mut Vec<u8>) };
    out.extend_from_slice(unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), size as usize) });
    size as i64
}

unsafe extern "C" fn stream_read(stream: *const ClapIStream, buffer: *mut c_void, size: u64) -> i64 {
    let (data, at) = unsafe { &mut *((*stream).ctx as *mut (&[u8], usize)) };
    let n = (size as usize).min(data.len() - *at);
    unsafe { std::ptr::copy_nonoverlapping(data[*at..].as_ptr(), buffer.cast::<u8>(), n) };
    *at += n;
    n as i64
}

struct Events {
    values: Vec<ClapEventParamValue>,
}

unsafe fn events_of<'a>(list: *const ClapInputEvents) -> &'a Events {
    unsafe { &*((*list).ctx as *const Events) }
}

unsafe extern "C" fn events_size(list: *const ClapInputEvents) -> u32 {
    unsafe { events_of(list) }.values.len() as u32
}

unsafe extern "C" fn events_get(list: *const ClapInputEvents, index: u32) -> *const ClapEventHeader {
    unsafe { events_of(list) }.values.get(index as usize).map_or(std::ptr::null(), |e| &e.header)
}

unsafe extern "C" fn events_ignore(_: *const ClapOutputEvents, _: *const ClapEventHeader) -> bool {
    true
}

/// A plugin made from a file, ready to process stereo sound at 48 kHz.
pub struct Plugin {
    path: PathBuf,
    plugin: *const ClapPlugin,
    params: *const ClapPluginParams,
    _host: Box<ClapHost>,
    host_state: Box<HostState>,
    editor: Option<crate::editor::EditorWindow>,
    processing: bool,
    pending: Vec<(u32, f64)>,
    steady: i64,
}

pub const MAX_BLOCK: usize = 512;

impl Plugin {
    /// Makes the plugin with `id` from the file at `path`.
    pub fn open(path: &Path, id: &str, rate: f64) -> Result<Plugin, String> {
        let entry = entry_of(path)?;
        let made = Self::make(path, entry, id, rate);
        if made.is_err() {
            release(path);
        }
        made
    }

    fn make(path: &Path, entry: *const ClapPluginEntry, id: &str, rate: f64) -> Result<Plugin, String> {
        let host_state = Box::new(HostState::default());
        let host = Box::new(ClapHost {
            clap_version: VERSION,
            host_data: (&*host_state as *const HostState).cast_mut().cast(),
            name: c"Kaleido Suite".as_ptr(),
            vendor: c"Kaleido".as_ptr(),
            url: c"".as_ptr(),
            version: c"3".as_ptr(),
            get_extension: host_extension,
            request_restart: no_request,
            request_process: no_request,
            request_callback,
        });
        let factory = factory(entry).ok_or_else(|| "The file holds no plugins".to_owned())?;
        let wanted = CString::new(id).map_err(|_| "A plugin id cannot hold a zero byte".to_owned())?;
        unsafe {
            let plugin = ((*factory).create_plugin)(factory, &*host, wanted.as_ptr());
            if plugin.is_null() {
                return Err(format!("The file has no plugin {id}"));
            }
            if !((*plugin).init)(plugin) {
                ((*plugin).destroy)(plugin);
                return Err(format!("{id} would not start"));
            }
            let params = ((*plugin).get_extension)(plugin, c"clap.params".as_ptr()) as *const ClapPluginParams;
            if !((*plugin).activate)(plugin, rate, 1, MAX_BLOCK as u32) {
                ((*plugin).destroy)(plugin);
                return Err(format!("{id} would not run at {rate} Hz"));
            }
            let processing = ((*plugin).start_processing)(plugin);
            Ok(Plugin { path: path.to_path_buf(), plugin, params, _host: host, host_state, editor: None, processing, pending: Vec::new(), steady: 0 })
        }
    }
}

impl Effect for Plugin {
    fn params(&self) -> Vec<Param> {
        if self.params.is_null() {
            return Vec::new();
        }
        unsafe {
            let p = &*self.params;
            (0..(p.count)(self.plugin))
                .filter_map(|i| {
                    let mut info: ClapParamInfo = std::mem::zeroed();
                    if !(p.get_info)(self.plugin, i, &mut info) || info.flags & (PARAM_IS_HIDDEN | PARAM_IS_READONLY) != 0 {
                        return None;
                    }
                    let mut value = info.default_value;
                    (p.get_value)(self.plugin, info.id, &mut value);
                    Some(Param { id: info.id, name: text(info.name.as_ptr()), min: info.min_value, max: info.max_value, value })
                })
                .collect()
        }
    }

    fn set(&mut self, id: u32, value: f64) {
        self.pending.retain(|(p, _)| *p != id);
        self.pending.push((id, value));
    }

    fn process(&mut self, sound: &mut [[f32; 2]]) {
        if !self.processing {
            return;
        }
        let mut input = [vec![0.0f32; MAX_BLOCK], vec![0.0f32; MAX_BLOCK]];
        let mut output = [vec![0.0f32; MAX_BLOCK], vec![0.0f32; MAX_BLOCK]];
        for block in sound.chunks_mut(MAX_BLOCK) {
            for (i, frame) in block.iter().enumerate() {
                input[0][i] = frame[0];
                input[1][i] = frame[1];
            }
            let mut events = Events {
                values: self
                    .pending
                    .drain(..)
                    .map(|(param_id, value)| ClapEventParamValue {
                        header: ClapEventHeader { size: size_of::<ClapEventParamValue>() as u32, time: 0, space_id: 0, kind: EVENT_PARAM_VALUE, flags: 0 },
                        param_id,
                        cookie: std::ptr::null_mut(),
                        note_id: -1,
                        port_index: -1,
                        channel: -1,
                        key: -1,
                        value,
                    })
                    .collect(),
            };
            let in_events = ClapInputEvents { ctx: (&mut events as *mut Events).cast(), size: events_size, get: events_get };
            let out_events = ClapOutputEvents { ctx: std::ptr::null_mut(), try_push: events_ignore };
            let mut in_channels = [input[0].as_mut_ptr(), input[1].as_mut_ptr()];
            let mut out_channels = [output[0].as_mut_ptr(), output[1].as_mut_ptr()];
            let inputs = ClapAudioBuffer { data32: in_channels.as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: 2, latency: 0, constant_mask: 0 };
            let mut outputs = ClapAudioBuffer { data32: out_channels.as_mut_ptr(), data64: std::ptr::null_mut(), channel_count: 2, latency: 0, constant_mask: 0 };
            let process = ClapProcess {
                steady_time: self.steady,
                frames_count: block.len() as u32,
                transport: std::ptr::null(),
                audio_inputs: &inputs,
                audio_outputs: &mut outputs,
                audio_inputs_count: 1,
                audio_outputs_count: 1,
                in_events: &in_events,
                out_events: &out_events,
            };
            let status = unsafe { ((*self.plugin).process)(self.plugin, &process) };
            self.steady += block.len() as i64;
            if status != 0 {
                for (i, frame) in block.iter_mut().enumerate() {
                    *frame = [output[0][i], output[1][i]];
                }
            }
        }
    }

    fn reset(&mut self) {
        unsafe { ((*self.plugin).reset)(self.plugin) };
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        let ext = unsafe { ((*self.plugin).get_extension)(self.plugin, c"clap.state".as_ptr()) } as *const ClapPluginState;
        if ext.is_null() {
            return None;
        }
        let mut bytes: Vec<u8> = Vec::new();
        let stream = ClapOStream { ctx: (&mut bytes as *mut Vec<u8>).cast(), write: stream_write };
        unsafe { ((*ext).save)(self.plugin, &stream) }.then_some(bytes)
    }

    fn load_state(&mut self, state: &[u8]) -> bool {
        let ext = unsafe { ((*self.plugin).get_extension)(self.plugin, c"clap.state".as_ptr()) } as *const ClapPluginState;
        if ext.is_null() {
            return false;
        }
        let mut source: (&[u8], usize) = (state, 0);
        let stream = ClapIStream { ctx: (&mut source as *mut (&[u8], usize)).cast(), read: stream_read };
        unsafe { ((*ext).load)(self.plugin, &stream) }
    }

    fn open_editor(&mut self, title: &str) -> Result<(), String> {
        if self.editor.is_some() {
            return Ok(());
        }
        let gui = unsafe { ((*self.plugin).get_extension)(self.plugin, c"clap.gui".as_ptr()) } as *const ClapPluginGui;
        if gui.is_null() {
            return Err("This plugin has no window of its own".to_owned());
        }
        unsafe {
            let g = &*gui;
            if !(g.is_api_supported)(self.plugin, c"win32".as_ptr(), false) || !(g.create)(self.plugin, c"win32".as_ptr(), false) {
                return Err("This plugin's window cannot be put in one of ours".to_owned());
            }
            let (mut width, mut height) = (640u32, 400u32);
            (g.get_size)(self.plugin, &mut width, &mut height);
            let window = crate::editor::EditorWindow::new(title, width, height)?;
            self.host_state.window.store(window.handle().0 as isize, std::sync::atomic::Ordering::Relaxed);
            let parent = ClapWindow { api: c"win32".as_ptr(), handle: window.handle().0 };
            if !(g.set_parent)(self.plugin, &parent) {
                (g.destroy)(self.plugin);
                return Err("This plugin's window cannot be put in one of ours".to_owned());
            }
            (g.show)(self.plugin);
            window.show();
            self.editor = Some(window);
        }
        Ok(())
    }

    fn editor_closed(&self) -> bool {
        self.editor.as_ref().is_none_or(|w| w.closed())
    }

    fn close_editor(&mut self) {
        let Some(window) = self.editor.take() else { return };
        let gui = unsafe { ((*self.plugin).get_extension)(self.plugin, c"clap.gui".as_ptr()) } as *const ClapPluginGui;
        if !gui.is_null() {
            unsafe {
                ((*gui).hide)(self.plugin);
                ((*gui).destroy)(self.plugin);
            }
        }
        self.host_state.window.store(0, std::sync::atomic::Ordering::Relaxed);
        drop(window);
    }

    fn idle(&mut self) {
        if self.host_state.callback.swap(false, std::sync::atomic::Ordering::Relaxed) {
            unsafe { ((*self.plugin).on_main_thread)(self.plugin) };
        }
        let due: Vec<u32> = match self.host_state.timers.lock() {
            Ok(mut timers) => timers
                .iter_mut()
                .filter(|t| t.2.elapsed().as_millis() >= u128::from(t.1))
                .map(|t| {
                    t.2 = std::time::Instant::now();
                    t.0
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        if !due.is_empty() {
            let timer = unsafe { ((*self.plugin).get_extension)(self.plugin, c"clap.timer-support".as_ptr()) } as *const ClapPluginTimerSupport;
            if !timer.is_null() {
                due.into_iter().for_each(|id| unsafe { ((*timer).on_timer)(self.plugin, id) });
            }
        }
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        self.close_editor();
        unsafe {
            if self.processing {
                ((*self.plugin).stop_processing)(self.plugin);
            }
            ((*self.plugin).deactivate)(self.plugin);
            ((*self.plugin).destroy)(self.plugin);
        }
        release(&self.path);
    }
}

/// The plugins of a chain, made and set as their slots say; the ones switched off are
/// left out.
pub struct Chain {
    plugins: Vec<Box<dyn Effect>>,
    pub problems: Vec<String>,
}

impl Chain {
    pub fn build(slots: &[PluginSlot], rate: f64) -> Chain {
        let mut problems = Vec::new();
        let plugins = slots
            .iter()
            .filter(|s| s.enabled)
            .filter_map(|slot| match open(slot.format, &slot.path, &slot.id, rate) {
                Ok(mut plugin) => {
                    if let Some(state) = &slot.state {
                        plugin.load_state(state);
                    }
                    for param in &slot.params {
                        plugin.set(param.id, param.value);
                    }
                    Some(plugin)
                }
                Err(why) => {
                    problems.push(format!("{}: {why}", slot.name));
                    None
                }
            })
            .collect();
        Chain { plugins, problems }
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Sets parameter `id` of its `nth` plugin (counting only those switched on).
    pub fn set(&mut self, nth: usize, id: u32, value: f64) {
        if let Some(plugin) = self.plugins.get_mut(nth) {
            plugin.set(id, value);
        }
    }

    pub fn process(&mut self, sound: &mut [[f32; 2]]) {
        for plugin in &mut self.plugins {
            plugin.process(sound);
        }
    }

    pub fn reset(&mut self) {
        self.plugins.iter_mut().for_each(|plugin| plugin.reset());
    }
}

#[cfg(test)]
pub mod gain {
    //! A CLAP plugin built into the tests: one parameter, the gain, applied to both
    //! channels.
    use super::*;

    #[repr(C)]
    struct Instance {
        plugin: ClapPlugin,
        gain: f64,
    }

    unsafe fn instance<'a>(plugin: *const ClapPlugin) -> &'a mut Instance {
        unsafe { &mut *(plugin as *mut Instance) }
    }

    struct Strings;
    impl Strings {
        const ID: &'static CStr = c"test.gain";
    }

    static DESCRIPTOR: SyncDescriptor = SyncDescriptor(ClapPluginDescriptor {
        clap_version: VERSION,
        id: Strings::ID.as_ptr(),
        name: c"Test Gain".as_ptr(),
        vendor: c"".as_ptr(),
        url: c"".as_ptr(),
        manual_url: c"".as_ptr(),
        support_url: c"".as_ptr(),
        version: c"1".as_ptr(),
        description: c"".as_ptr(),
        features: std::ptr::null(),
    });

    struct SyncDescriptor(ClapPluginDescriptor);
    unsafe impl Sync for SyncDescriptor {}

    unsafe extern "C" fn yes(_: *const ClapPlugin) -> bool {
        true
    }
    unsafe extern "C" fn nothing(_: *const ClapPlugin) {}
    unsafe extern "C" fn activate(_: *const ClapPlugin, _: f64, _: u32, _: u32) -> bool {
        true
    }
    unsafe extern "C" fn on_main(_: *const ClapPlugin) {}

    unsafe extern "C" fn destroy(plugin: *const ClapPlugin) {
        drop(unsafe { Box::from_raw(plugin as *mut Instance) });
    }

    unsafe extern "C" fn process(plugin: *const ClapPlugin, p: *const ClapProcess) -> i32 {
        unsafe {
            let p = &*p;
            let events = &*p.in_events;
            for i in 0..(events.size)(events) {
                let header = (events.get)(events, i);
                if (*header).kind == EVENT_PARAM_VALUE {
                    let event = &*(header as *const ClapEventParamValue);
                    if event.param_id == 7 {
                        instance(plugin).gain = event.value;
                    }
                }
            }
            let (input, output) = (&*p.audio_inputs, &mut *p.audio_outputs);
            for ch in 0..2 {
                let from = *input.data32.add(ch);
                let to = *output.data32.add(ch);
                for i in 0..p.frames_count as usize {
                    *to.add(i) = *from.add(i) * instance(plugin).gain as f32;
                }
            }
            1
        }
    }

    unsafe extern "C" fn count(_: *const ClapPlugin) -> u32 {
        1
    }
    unsafe extern "C" fn get_info(_: *const ClapPlugin, index: u32, info: *mut ClapParamInfo) -> bool {
        if index != 0 {
            return false;
        }
        unsafe {
            (*info).id = 7;
            (*info).flags = 0;
            for (i, b) in b"Gain\0".iter().enumerate() {
                (*info).name[i] = *b as c_char;
            }
            (*info).min_value = 0.0;
            (*info).max_value = 2.0;
            (*info).default_value = 1.0;
        }
        true
    }
    unsafe extern "C" fn get_value(plugin: *const ClapPlugin, _: u32, value: *mut f64) -> bool {
        unsafe { *value = instance(plugin).gain };
        true
    }
    unsafe extern "C" fn to_text(_: *const ClapPlugin, _: u32, _: f64, _: *mut c_char, _: u32) -> bool {
        false
    }
    unsafe extern "C" fn from_text(_: *const ClapPlugin, _: u32, _: *const c_char, _: *mut f64) -> bool {
        false
    }
    unsafe extern "C" fn flush(_: *const ClapPlugin, _: *const ClapInputEvents, _: *const ClapOutputEvents) {}

    struct SyncParams(ClapPluginParams);
    unsafe impl Sync for SyncParams {}
    static PARAMS: SyncParams = SyncParams(ClapPluginParams { count, get_info, get_value, value_to_text: to_text, text_to_value: from_text, flush });

    unsafe extern "C" fn save(plugin: *const ClapPlugin, stream: *const ClapOStream) -> bool {
        let bytes = unsafe { instance(plugin).gain }.to_le_bytes();
        unsafe { ((*stream).write)(stream, bytes.as_ptr().cast(), 8) == 8 }
    }
    unsafe extern "C" fn load(plugin: *const ClapPlugin, stream: *const ClapIStream) -> bool {
        let mut bytes = [0u8; 8];
        let read = unsafe { ((*stream).read)(stream, bytes.as_mut_ptr().cast(), 8) };
        unsafe { instance(plugin).gain = f64::from_le_bytes(bytes) };
        read == 8
    }

    struct SyncState(ClapPluginState);
    unsafe impl Sync for SyncState {}
    static STATE: SyncState = SyncState(ClapPluginState { save, load });

    unsafe extern "C" fn extension(_: *const ClapPlugin, id: *const c_char) -> *const c_void {
        match unsafe { CStr::from_ptr(id) }.to_bytes() {
            b"clap.params" => (&PARAMS.0 as *const ClapPluginParams).cast(),
            b"clap.state" => (&STATE.0 as *const ClapPluginState).cast(),
            _ => std::ptr::null(),
        }
    }

    fn made() -> ClapPlugin {
        ClapPlugin {
            desc: &DESCRIPTOR.0,
            plugin_data: std::ptr::null_mut(),
            init: yes,
            destroy,
            activate,
            deactivate: nothing,
            start_processing: yes,
            stop_processing: nothing,
            reset: nothing,
            process,
            get_extension: extension,
            on_main_thread: on_main,
        }
    }

    unsafe extern "C" fn plugin_count(_: *const ClapPluginFactory) -> u32 {
        1
    }
    unsafe extern "C" fn descriptor(_: *const ClapPluginFactory, _: u32) -> *const ClapPluginDescriptor {
        &DESCRIPTOR.0
    }
    unsafe extern "C" fn create(_: *const ClapPluginFactory, _: *const ClapHost, id: *const c_char) -> *const ClapPlugin {
        if unsafe { CStr::from_ptr(id) } != Strings::ID {
            return std::ptr::null();
        }
        Box::into_raw(Box::new(Instance { plugin: made(), gain: 1.0 })).cast()
    }

    struct SyncFactory(ClapPluginFactory);
    unsafe impl Sync for SyncFactory {}
    static FACTORY: SyncFactory = SyncFactory(ClapPluginFactory { get_plugin_count: plugin_count, get_plugin_descriptor: descriptor, create_plugin: create });

    unsafe extern "C" fn init(_: *const c_char) -> bool {
        true
    }
    unsafe extern "C" fn deinit() {}
    unsafe extern "C" fn get_factory(id: *const c_char) -> *const c_void {
        if unsafe { CStr::from_ptr(id) } == c"clap.plugin-factory" { (&FACTORY.0 as *const ClapPluginFactory).cast() } else { std::ptr::null() }
    }

    pub static ENTRY: ClapPluginEntry = ClapPluginEntry { clap_version: VERSION, init, deinit, get_factory };

    /// Makes the test plugin loadable as if it were the file at `path`.
    pub fn install(path: &Path) {
        register(path, &ENTRY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyed_values_run_between_their_keys() {
        let mut keys = Vec::new();
        set_key(&mut keys, 7, 2.0, 1.0, 0.01, false);
        set_key(&mut keys, 7, 0.0, 0.0, 0.01, false);
        set_key(&mut keys, 9, 1.0, 5.0, 0.01, false);
        assert_eq!([value_at(&keys, 7, -1.0, 0.5), value_at(&keys, 7, 1.0, 0.5), value_at(&keys, 7, 3.0, 0.5)], [0.0, 0.5, 1.0]);
        assert_eq!(value_at(&keys, 8, 1.0, 0.25), 0.25, "a parameter without keys keeps its value");
        set_key(&mut keys, 7, 2.005, 0.8, 0.01, false);
        assert_eq!(value_at(&keys, 7, 2.0, 0.5), 0.8, "a key near one already there changes it");
        set_key(&mut keys, 7, 2.0, 0.0, 0.01, true);
        assert_eq!(keys.iter().filter(|k| k.id == 7).count(), 1);
    }

    #[test]
    fn a_plugin_is_listed_set_and_run_over_the_sound() {
        let file = Path::new("built-in/test-gain.clap");
        gain::install(file);
        assert_eq!(describe(file).unwrap(), (PluginFormat::Clap, vec![("test.gain".to_owned(), "Test Gain".to_owned())]));
        let mut plugin = Plugin::open(file, "test.gain", 48_000.0).unwrap();
        assert_eq!(plugin.params(), [Param { id: 7, name: "Gain".to_owned(), min: 0.0, max: 2.0, value: 1.0 }]);
        plugin.set(7, 0.5);
        let mut sound = vec![[0.8f32, -0.4]; 1200];
        plugin.process(&mut sound);
        assert!(sound.iter().all(|f| (f[0] - 0.4).abs() < 1e-6 && (f[1] + 0.2).abs() < 1e-6));
        let saved = plugin.save_state().expect("it saves its gain");
        assert_eq!(saved, 0.5f64.to_le_bytes());
        drop(plugin);
        let mut again = Plugin::open(file, "test.gain", 48_000.0).unwrap();
        assert!(again.load_state(&saved));
        assert_eq!(again.params()[0].value, 0.5, "and takes it back");
        assert!(again.editor_closed() && again.open_editor("Test").is_err(), "it has no window, and says so");
        drop(again);
        assert!(Plugin::open(file, "other.id", 48_000.0).is_err());
        let bytes = [0u8, 1, 2, 250, 251, 252, 253];
        assert_eq!(base64::encode(&bytes), "AAEC+vv8/Q==");
        assert_eq!(base64::decode("AAEC+vv8/Q==").as_deref(), Some(&bytes[..]));
        assert_eq!(base64::decode(&base64::encode(b"ab")).as_deref(), Some(&b"ab"[..]));

        let slots = [
            PluginSlot { path: file.to_path_buf(), id: "test.gain".to_owned(), name: "Test Gain".to_owned(), params: vec![Param { id: 7, name: "Gain".to_owned(), min: 0.0, max: 2.0, value: 1.5 }], ..PluginSlot::default() },
            PluginSlot { path: PathBuf::from("built-in/chain-gain.vst3"), format: PluginFormat::Vst3, id: crate::vst3::cid_text(&crate::vst3::gain::CLASS), name: "Test Gain".to_owned(), params: vec![Param { id: 3, name: "Gain".to_owned(), min: 0.0, max: 1.0, value: 0.25 }], ..PluginSlot::default() },
            PluginSlot { path: PathBuf::from("missing.clap"), name: "Gone".to_owned(), ..PluginSlot::default() },
        ];
        crate::vst3::gain::install(Path::new("built-in/chain-gain.vst3"));
        let mut chain = Chain::build(&slots, 48_000.0);
        assert_eq!(chain.problems.len(), 1, "{:?}", chain.problems);
        let mut sound = vec![[0.2f32, 0.2]; 10];
        chain.process(&mut sound);
        assert!((sound[0][0] - 0.15).abs() < 1e-6, "a CLAP and a VST3 effect, one after the other: {:?}", sound[0]);
        assert!(installed(&[PathBuf::from("no/such/folder")]).is_empty());
        assert_eq!((PluginFormat::of(Path::new("a/Pro-Q 4.VST3")), PluginFormat::of(Path::new("b.dll"))), (Some(PluginFormat::Vst3), None));
    }
}
