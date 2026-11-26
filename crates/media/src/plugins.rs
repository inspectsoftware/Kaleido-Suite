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

/// A plugin in a chain: its file and format, which of the file's plugins it is, its
/// name, and the parameters set on it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PluginSlot {
    pub path: PathBuf,
    pub format: PluginFormat,
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub params: Vec<Param>,
}

impl Default for PluginSlot {
    fn default() -> Self {
        Self { path: PathBuf::new(), format: PluginFormat::Clap, id: String::new(), name: String::new(), enabled: true, params: Vec::new() }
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

unsafe extern "C" fn no_extension(_: *const ClapHost, _: *const c_char) -> *const c_void {
    std::ptr::null()
}

unsafe extern "C" fn no_request(_: *const ClapHost) {}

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
        let host = Box::new(ClapHost {
            clap_version: VERSION,
            host_data: std::ptr::null_mut(),
            name: c"Kaleido Suite".as_ptr(),
            vendor: c"Kaleido".as_ptr(),
            url: c"".as_ptr(),
            version: c"2".as_ptr(),
            get_extension: no_extension,
            request_restart: no_request,
            request_process: no_request,
            request_callback: no_request,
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
            Ok(Plugin { path: path.to_path_buf(), plugin, params, _host: host, processing, pending: Vec::new(), steady: 0 })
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
}

impl Drop for Plugin {
    fn drop(&mut self) {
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

    unsafe extern "C" fn extension(_: *const ClapPlugin, id: *const c_char) -> *const c_void {
        if unsafe { CStr::from_ptr(id) } == c"clap.params" { (&PARAMS.0 as *const ClapPluginParams).cast() } else { std::ptr::null() }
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
        drop(plugin);
        assert!(Plugin::open(file, "other.id", 48_000.0).is_err());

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
