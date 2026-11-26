//! Audio effects from VST3 plugins.
//!
//! The interfaces below mirror the VST3 SDK's COM-style vtables and structures
//! (<https://github.com/steinbergmedia/vst3sdk>, pluginterfaces), with their interface
//! ids in the byte order the SDK uses on Windows.
use crate::plugins::{Effect, MAX_BLOCK, Param};
use std::{
    collections::HashMap,
    ffi::{c_char, c_void},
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

pub type Iid = [u8; 16];

const fn iid(l1: u32, l2: u32, l3: u32, l4: u32) -> Iid {
    let (a, b, c, d) = (l1.to_le_bytes(), l2.to_be_bytes(), l3.to_be_bytes(), l4.to_be_bytes());
    [a[0], a[1], a[2], a[3], b[1], b[0], b[3], b[2], c[0], c[1], c[2], c[3], d[0], d[1], d[2], d[3]]
}

pub const FUNKNOWN: Iid = iid(0x0000_0000, 0x0000_0000, 0xC000_0000, 0x0000_0046);
pub const PLUGIN_BASE: Iid = iid(0x2288_8DDB, 0x156E_45AE, 0x8358_B348, 0x0819_0625);
pub const COMPONENT: Iid = iid(0xE831_FF31, 0xF2D5_4301, 0x928E_BBEE, 0x2569_7802);
pub const AUDIO_PROCESSOR: Iid = iid(0x4204_3F99, 0xB7DA_453C, 0xA569_E79D, 0x9AAE_C33D);
pub const EDIT_CONTROLLER: Iid = iid(0xDCD7_BBE3, 0x7742_448D, 0xA874_AACC, 0x979C_759E);
pub const CONNECTION_POINT: Iid = iid(0x70A4_156F, 0x6E6E_4026, 0x9891_48BF, 0xAA60_D8D1);
pub const HOST_APPLICATION: Iid = iid(0x58E5_95CC, 0xDB2D_4969, 0x8B6A_AF8C, 0x36A6_64E5);
pub const COMPONENT_HANDLER: Iid = iid(0x93A0_BEA3, 0x0BD0_45DB, 0x8E89_0B0C, 0xC1E4_6AC6);
pub const BSTREAM: Iid = iid(0xC3BF_6EA2, 0x3099_4752, 0x9B6B_F990, 0x1EE3_3E9B);
pub const PLUG_FRAME: Iid = iid(0x367F_AF01, 0xAFA9_4693, 0x8D4D_A2A0, 0xED08_82A3);

pub const RESULT_OK: i32 = 0;
pub const NO_INTERFACE: i32 = 0x8000_4002_u32 as i32;
pub const NOT_IMPLEMENTED: i32 = 0x8000_4001_u32 as i32;

const AUDIO: i32 = 0;
const INPUT: i32 = 0;
const OUTPUT: i32 = 1;
const STEREO: u64 = 0b11;
const PARAM_READ_ONLY: i32 = 1 << 1;
const PARAM_HIDDEN: i32 = 1 << 4;
const PARAM_PROGRAM_CHANGE: i32 = 1 << 15;

pub type Object = *mut c_void;

#[repr(C)]
pub struct Unknown {
    pub query_interface: unsafe extern "system" fn(this: Object, iid: *const Iid, out: *mut Object) -> i32,
    pub add_ref: unsafe extern "system" fn(this: Object) -> u32,
    pub release: unsafe extern "system" fn(this: Object) -> u32,
}

#[repr(C)]
pub struct PFactoryInfo {
    pub vendor: [c_char; 64],
    pub url: [c_char; 256],
    pub email: [c_char; 128],
    pub flags: i32,
}

#[repr(C)]
pub struct PClassInfo {
    pub cid: Iid,
    pub cardinality: i32,
    pub category: [c_char; 32],
    pub name: [c_char; 64],
}

#[repr(C)]
pub struct FactoryVtbl {
    pub unknown: Unknown,
    pub get_factory_info: unsafe extern "system" fn(this: Object, info: *mut PFactoryInfo) -> i32,
    pub count_classes: unsafe extern "system" fn(this: Object) -> i32,
    pub get_class_info: unsafe extern "system" fn(this: Object, index: i32, info: *mut PClassInfo) -> i32,
    pub create_instance: unsafe extern "system" fn(this: Object, cid: *const c_char, iid: *const c_char, out: *mut Object) -> i32,
}

#[repr(C)]
pub struct BusInfo {
    pub media_type: i32,
    pub direction: i32,
    pub channel_count: i32,
    pub name: [u16; 128],
    pub bus_type: i32,
    pub flags: u32,
}

#[repr(C)]
pub struct ComponentVtbl {
    pub unknown: Unknown,
    pub initialize: unsafe extern "system" fn(this: Object, context: Object) -> i32,
    pub terminate: unsafe extern "system" fn(this: Object) -> i32,
    pub get_controller_class_id: unsafe extern "system" fn(this: Object, cid: *mut Iid) -> i32,
    pub set_io_mode: unsafe extern "system" fn(this: Object, mode: i32) -> i32,
    pub get_bus_count: unsafe extern "system" fn(this: Object, media: i32, direction: i32) -> i32,
    pub get_bus_info: unsafe extern "system" fn(this: Object, media: i32, direction: i32, index: i32, info: *mut BusInfo) -> i32,
    pub get_routing_info: unsafe extern "system" fn(this: Object, input: *mut c_void, output: *mut c_void) -> i32,
    pub activate_bus: unsafe extern "system" fn(this: Object, media: i32, direction: i32, index: i32, state: u8) -> i32,
    pub set_active: unsafe extern "system" fn(this: Object, state: u8) -> i32,
    pub set_state: unsafe extern "system" fn(this: Object, stream: Object) -> i32,
    pub get_state: unsafe extern "system" fn(this: Object, stream: Object) -> i32,
}

#[repr(C)]
pub struct ProcessSetup {
    pub process_mode: i32,
    pub symbolic_sample_size: i32,
    pub max_samples_per_block: i32,
    pub sample_rate: f64,
}

#[repr(C)]
pub struct AudioBusBuffers {
    pub num_channels: i32,
    pub silence_flags: u64,
    pub channel_buffers32: *mut *mut f32,
}

#[repr(C)]
pub struct ProcessData {
    pub process_mode: i32,
    pub symbolic_sample_size: i32,
    pub num_samples: i32,
    pub num_inputs: i32,
    pub num_outputs: i32,
    pub inputs: *mut AudioBusBuffers,
    pub outputs: *mut AudioBusBuffers,
    pub input_parameter_changes: Object,
    pub output_parameter_changes: Object,
    pub input_events: Object,
    pub output_events: Object,
    pub process_context: *mut c_void,
}

#[repr(C)]
pub struct ProcessorVtbl {
    pub unknown: Unknown,
    pub set_bus_arrangements: unsafe extern "system" fn(this: Object, inputs: *mut u64, num_ins: i32, outputs: *mut u64, num_outs: i32) -> i32,
    pub get_bus_arrangement: unsafe extern "system" fn(this: Object, direction: i32, index: i32, arrangement: *mut u64) -> i32,
    pub can_process_sample_size: unsafe extern "system" fn(this: Object, size: i32) -> i32,
    pub get_latency_samples: unsafe extern "system" fn(this: Object) -> u32,
    pub setup_processing: unsafe extern "system" fn(this: Object, setup: *mut ProcessSetup) -> i32,
    pub set_processing: unsafe extern "system" fn(this: Object, state: u8) -> i32,
    pub process: unsafe extern "system" fn(this: Object, data: *mut ProcessData) -> i32,
    pub get_tail_samples: unsafe extern "system" fn(this: Object) -> u32,
}

#[repr(C)]
pub struct ParameterInfo {
    pub id: u32,
    pub title: [u16; 128],
    pub short_title: [u16; 128],
    pub units: [u16; 128],
    pub step_count: i32,
    pub default_normalized_value: f64,
    pub unit_id: i32,
    pub flags: i32,
}

#[repr(C)]
pub struct ControllerVtbl {
    pub unknown: Unknown,
    pub initialize: unsafe extern "system" fn(this: Object, context: Object) -> i32,
    pub terminate: unsafe extern "system" fn(this: Object) -> i32,
    pub set_component_state: unsafe extern "system" fn(this: Object, stream: Object) -> i32,
    pub set_state: unsafe extern "system" fn(this: Object, stream: Object) -> i32,
    pub get_state: unsafe extern "system" fn(this: Object, stream: Object) -> i32,
    pub get_parameter_count: unsafe extern "system" fn(this: Object) -> i32,
    pub get_parameter_info: unsafe extern "system" fn(this: Object, index: i32, info: *mut ParameterInfo) -> i32,
    pub get_param_string_by_value: unsafe extern "system" fn(this: Object, id: u32, value: f64, out: *mut u16) -> i32,
    pub get_param_value_by_string: unsafe extern "system" fn(this: Object, id: u32, text: *const u16, value: *mut f64) -> i32,
    pub normalized_param_to_plain: unsafe extern "system" fn(this: Object, id: u32, value: f64) -> f64,
    pub plain_param_to_normalized: unsafe extern "system" fn(this: Object, id: u32, value: f64) -> f64,
    pub get_param_normalized: unsafe extern "system" fn(this: Object, id: u32) -> f64,
    pub set_param_normalized: unsafe extern "system" fn(this: Object, id: u32, value: f64) -> i32,
    pub set_component_handler: unsafe extern "system" fn(this: Object, handler: Object) -> i32,
    pub create_view: unsafe extern "system" fn(this: Object, name: *const c_char) -> Object,
}

#[repr(C)]
pub struct ConnectionVtbl {
    pub unknown: Unknown,
    pub connect: unsafe extern "system" fn(this: Object, other: Object) -> i32,
    pub disconnect: unsafe extern "system" fn(this: Object, other: Object) -> i32,
    pub notify: unsafe extern "system" fn(this: Object, message: Object) -> i32,
}

#[repr(C)]
pub struct ChangesVtbl {
    pub unknown: Unknown,
    pub get_parameter_count: unsafe extern "system" fn(this: Object) -> i32,
    pub get_parameter_data: unsafe extern "system" fn(this: Object, index: i32) -> Object,
    pub add_parameter_data: unsafe extern "system" fn(this: Object, id: *const u32, index: *mut i32) -> Object,
}

#[repr(C)]
pub struct QueueVtbl {
    pub unknown: Unknown,
    pub get_parameter_id: unsafe extern "system" fn(this: Object) -> u32,
    pub get_point_count: unsafe extern "system" fn(this: Object) -> i32,
    pub get_point: unsafe extern "system" fn(this: Object, index: i32, offset: *mut i32, value: *mut f64) -> i32,
    pub add_point: unsafe extern "system" fn(this: Object, offset: i32, value: f64, index: *mut i32) -> i32,
}

#[repr(C)]
pub struct StreamVtbl {
    pub unknown: Unknown,
    pub read: unsafe extern "system" fn(this: Object, buffer: *mut c_void, bytes: i32, read: *mut i32) -> i32,
    pub write: unsafe extern "system" fn(this: Object, buffer: *const c_void, bytes: i32, written: *mut i32) -> i32,
    pub seek: unsafe extern "system" fn(this: Object, pos: i64, mode: i32, result: *mut i64) -> i32,
    pub tell: unsafe extern "system" fn(this: Object, pos: *mut i64) -> i32,
}

#[repr(C)]
pub struct HandlerVtbl {
    pub unknown: Unknown,
    pub begin_edit: unsafe extern "system" fn(this: Object, id: u32) -> i32,
    pub perform_edit: unsafe extern "system" fn(this: Object, id: u32, value: f64) -> i32,
    pub end_edit: unsafe extern "system" fn(this: Object, id: u32) -> i32,
    pub restart_component: unsafe extern "system" fn(this: Object, flags: i32) -> i32,
}

#[repr(C)]
pub struct ViewRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
pub struct PlugViewVtbl {
    pub unknown: Unknown,
    pub is_platform_type_supported: unsafe extern "system" fn(this: Object, kind: *const c_char) -> i32,
    pub attached: unsafe extern "system" fn(this: Object, parent: *mut c_void, kind: *const c_char) -> i32,
    pub removed: unsafe extern "system" fn(this: Object) -> i32,
    pub on_wheel: unsafe extern "system" fn(this: Object, distance: f32) -> i32,
    pub on_key_down: unsafe extern "system" fn(this: Object, key: u16, code: i16, modifiers: i16) -> i32,
    pub on_key_up: unsafe extern "system" fn(this: Object, key: u16, code: i16, modifiers: i16) -> i32,
    pub get_size: unsafe extern "system" fn(this: Object, size: *mut ViewRect) -> i32,
    pub on_size: unsafe extern "system" fn(this: Object, size: *mut ViewRect) -> i32,
    pub on_focus: unsafe extern "system" fn(this: Object, state: u8) -> i32,
    pub set_frame: unsafe extern "system" fn(this: Object, frame: Object) -> i32,
    pub can_resize: unsafe extern "system" fn(this: Object) -> i32,
    pub check_size_constraint: unsafe extern "system" fn(this: Object, rect: *mut ViewRect) -> i32,
}

#[repr(C)]
pub struct PlugFrameVtbl {
    pub unknown: Unknown,
    pub resize_view: unsafe extern "system" fn(this: Object, view: Object, size: *mut ViewRect) -> i32,
}

#[repr(C)]
pub struct HostVtbl {
    pub unknown: Unknown,
    pub get_name: unsafe extern "system" fn(this: Object, name: *mut u16) -> i32,
    pub create_instance: unsafe extern "system" fn(this: Object, cid: *const Iid, iid: *const Iid, out: *mut Object) -> i32,
}

/// The vtable of the COM object at `object`.
unsafe fn vtable<'a, T>(object: Object) -> &'a T {
    unsafe { &**(object as *const *const T) }
}

unsafe fn query(object: Object, wanted: &Iid) -> Option<Object> {
    let mut out: Object = std::ptr::null_mut();
    let found = unsafe { (vtable::<Unknown>(object).query_interface)(object, wanted, &mut out) };
    (found == RESULT_OK && !out.is_null()).then_some(out)
}

unsafe fn release(object: Object) {
    if !object.is_null() {
        unsafe { (vtable::<Unknown>(object).release)(object) };
    }
}

fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())])
}

fn narrow(text: &[c_char]) -> String {
    let bytes: Vec<u8> = text.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A plugin class's id as text, as kept in a project.
pub fn cid_text(cid: &Iid) -> String {
    cid.iter().map(|b| format!("{b:02X}")).collect()
}

fn cid_from(text: &str) -> Option<Iid> {
    let mut cid = [0u8; 16];
    for (i, byte) in cid.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(cid)
}

/// The file Windows loads for a `.vst3`: the file itself, or the binary inside a
/// bundle folder.
pub fn binary_of(path: &Path) -> PathBuf {
    if path.is_dir() {
        let name = path.file_name().unwrap_or_default();
        return path.join("Contents").join("x86_64-win").join(name);
    }
    path.to_path_buf()
}

struct Module {
    library: Option<HMODULE>,
    factory: Object,
    users: usize,
}

unsafe impl Send for Module {}

static MODULES: Mutex<Option<HashMap<PathBuf, Module>>> = Mutex::new(None);

fn factory_of(path: &Path) -> Result<Object, String> {
    let mut all = MODULES.lock().map_err(|_| "The plugin list is broken".to_owned())?;
    let all = all.get_or_insert_with(HashMap::new);
    if let Some(module) = all.get_mut(path) {
        module.users += 1;
        return Ok(module.factory);
    }
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    unsafe {
        let library = LoadLibraryW(&HSTRING::from(binary_of(path).as_os_str())).map_err(|e| format!("Could not load {name}: {}", e.message()))?;
        if let Some(init) = GetProcAddress(library, s!("InitDll")) {
            let init: unsafe extern "system" fn() -> bool = std::mem::transmute(init);
            init();
        }
        let Some(get) = GetProcAddress(library, s!("GetPluginFactory")) else {
            let _ = FreeLibrary(library);
            return Err(format!("{name} is not a VST3 plugin"));
        };
        let get: unsafe extern "system" fn() -> Object = std::mem::transmute(get);
        let factory = get();
        if factory.is_null() {
            let _ = FreeLibrary(library);
            return Err(format!("{name} gave no plugins"));
        }
        all.insert(path.to_path_buf(), Module { library: Some(library), factory, users: 1 });
        Ok(factory)
    }
}

fn let_go(path: &Path) {
    let Ok(mut all) = MODULES.lock() else { return };
    let Some(all) = all.as_mut() else { return };
    let Some(module) = all.get_mut(path) else { return };
    module.users -= 1;
    if module.users == 0
        && let Some(module) = all.remove(path)
    {
        unsafe {
            release(module.factory);
            if let Some(library) = module.library {
                if let Some(exit) = GetProcAddress(library, s!("ExitDll")) {
                    let exit: unsafe extern "system" fn() -> bool = std::mem::transmute(exit);
                    exit();
                }
                let _ = FreeLibrary(library);
            }
        }
    }
}

/// Registers a factory that is already in the process (a plugin built into a test)
/// under `path`, as if its file had been loaded.
pub fn register(path: &Path, factory: Object) {
    if let Ok(mut all) = MODULES.lock() {
        all.get_or_insert_with(HashMap::new).entry(path.to_path_buf()).or_insert(Module { library: None, factory, users: 1 });
    }
}

/// The audio effects in the `.vst3` at `path`: each one's class id (as text) and name.
pub fn describe(path: &Path) -> Result<Vec<(String, String)>, String> {
    let factory = factory_of(path)?;
    let listed = unsafe {
        let f = vtable::<FactoryVtbl>(factory);
        (0..(f.count_classes)(factory))
            .filter_map(|i| {
                let mut info: PClassInfo = std::mem::zeroed();
                ((f.get_class_info)(factory, i, &mut info) == RESULT_OK && narrow(&info.category) == "Audio Module Class").then(|| (cid_text(&info.cid), narrow(&info.name)))
            })
            .collect::<Vec<_>>()
    };
    let_go(path);
    if listed.is_empty() { Err("The file holds no audio effects".to_owned()) } else { Ok(listed) }
}

#[repr(C)]
struct Host {
    vtbl: *const HostVtbl,
}

unsafe extern "system" fn host_query(this: Object, iid: *const Iid, out: *mut Object) -> i32 {
    unsafe {
        if *iid == FUNKNOWN || *iid == HOST_APPLICATION {
            *out = this;
            return RESULT_OK;
        }
        *out = std::ptr::null_mut();
    }
    NO_INTERFACE
}

unsafe extern "system" fn kept(_: Object) -> u32 {
    1
}

unsafe extern "system" fn host_name(_: Object, name: *mut u16) -> i32 {
    for (i, c) in "Kaleido Suite".encode_utf16().chain([0]).enumerate() {
        unsafe { *name.add(i) = c };
    }
    RESULT_OK
}

unsafe extern "system" fn host_create(_: Object, _: *const Iid, _: *const Iid, out: *mut Object) -> i32 {
    unsafe { *out = std::ptr::null_mut() };
    NOT_IMPLEMENTED
}

static HOST_VTBL: HostVtbl = HostVtbl { unknown: Unknown { query_interface: host_query, add_ref: kept, release: kept }, get_name: host_name, create_instance: host_create };

struct SyncHost(Host);
unsafe impl Sync for SyncHost {}
static HOST: SyncHost = SyncHost(Host { vtbl: &HOST_VTBL });

fn host() -> Object {
    (&HOST.0 as *const Host).cast_mut().cast()
}

#[repr(C)]
struct Queue {
    vtbl: *const QueueVtbl,
    id: u32,
    points: Vec<(i32, f64)>,
}

#[repr(C)]
struct Changes {
    vtbl: *const ChangesVtbl,
    queues: Vec<Box<Queue>>,
}

unsafe extern "system" fn only_unknown(this: Object, iid: *const Iid, out: *mut Object) -> i32 {
    unsafe {
        if *iid == FUNKNOWN {
            *out = this;
            return RESULT_OK;
        }
        *out = std::ptr::null_mut();
    }
    NO_INTERFACE
}

unsafe fn changes<'a>(this: Object) -> &'a mut Changes {
    unsafe { &mut *(this as *mut Changes) }
}

unsafe fn queue<'a>(this: Object) -> &'a mut Queue {
    unsafe { &mut *(this as *mut Queue) }
}

unsafe extern "system" fn changes_count(this: Object) -> i32 {
    unsafe { changes(this) }.queues.len() as i32
}

unsafe extern "system" fn changes_get(this: Object, index: i32) -> Object {
    unsafe { changes(this) }.queues.get_mut(index as usize).map_or(std::ptr::null_mut(), |q| (&mut **q as *mut Queue).cast())
}

unsafe extern "system" fn changes_add(this: Object, id: *const u32, index: *mut i32) -> Object {
    let all = unsafe { changes(this) };
    let id = unsafe { *id };
    let at = all.queues.iter().position(|q| q.id == id).unwrap_or_else(|| {
        all.queues.push(Box::new(Queue { vtbl: &QUEUE_VTBL, id, points: Vec::new() }));
        all.queues.len() - 1
    });
    if !index.is_null() {
        unsafe { *index = at as i32 };
    }
    (&mut *all.queues[at] as *mut Queue).cast()
}

unsafe extern "system" fn queue_id(this: Object) -> u32 {
    unsafe { queue(this) }.id
}

unsafe extern "system" fn queue_count(this: Object) -> i32 {
    unsafe { queue(this) }.points.len() as i32
}

unsafe extern "system" fn queue_get(this: Object, index: i32, offset: *mut i32, value: *mut f64) -> i32 {
    match unsafe { queue(this) }.points.get(index as usize) {
        Some((at, v)) => {
            unsafe { (*offset, *value) = (*at, *v) };
            RESULT_OK
        }
        None => 1,
    }
}

unsafe extern "system" fn queue_add(this: Object, offset: i32, value: f64, index: *mut i32) -> i32 {
    let q = unsafe { queue(this) };
    q.points.push((offset, value));
    if !index.is_null() {
        unsafe { *index = q.points.len() as i32 - 1 };
    }
    RESULT_OK
}

static CHANGES_VTBL: ChangesVtbl = ChangesVtbl { unknown: Unknown { query_interface: only_unknown, add_ref: kept, release: kept }, get_parameter_count: changes_count, get_parameter_data: changes_get, add_parameter_data: changes_add };
static QUEUE_VTBL: QueueVtbl = QueueVtbl { unknown: Unknown { query_interface: only_unknown, add_ref: kept, release: kept }, get_parameter_id: queue_id, get_point_count: queue_count, get_point: queue_get, add_point: queue_add };

#[repr(C)]
struct Stream {
    vtbl: *const StreamVtbl,
    data: Vec<u8>,
    at: usize,
}

unsafe fn stream<'a>(this: Object) -> &'a mut Stream {
    unsafe { &mut *(this as *mut Stream) }
}

unsafe extern "system" fn stream_query(this: Object, iid: *const Iid, out: *mut Object) -> i32 {
    unsafe {
        if *iid == FUNKNOWN || *iid == BSTREAM {
            *out = this;
            return RESULT_OK;
        }
        *out = std::ptr::null_mut();
    }
    NO_INTERFACE
}

unsafe extern "system" fn stream_read(this: Object, buffer: *mut c_void, bytes: i32, read: *mut i32) -> i32 {
    let s = unsafe { stream(this) };
    let n = (bytes.max(0) as usize).min(s.data.len().saturating_sub(s.at));
    unsafe { std::ptr::copy_nonoverlapping(s.data[s.at..].as_ptr(), buffer.cast::<u8>(), n) };
    s.at += n;
    if !read.is_null() {
        unsafe { *read = n as i32 };
    }
    RESULT_OK
}

unsafe extern "system" fn stream_write(this: Object, buffer: *const c_void, bytes: i32, written: *mut i32) -> i32 {
    let s = unsafe { stream(this) };
    let n = bytes.max(0) as usize;
    let end = s.at + n;
    if s.data.len() < end {
        s.data.resize(end, 0);
    }
    unsafe { std::ptr::copy_nonoverlapping(buffer.cast::<u8>(), s.data[s.at..].as_mut_ptr(), n) };
    s.at = end;
    if !written.is_null() {
        unsafe { *written = n as i32 };
    }
    RESULT_OK
}

unsafe extern "system" fn stream_seek(this: Object, pos: i64, mode: i32, result: *mut i64) -> i32 {
    let s = unsafe { stream(this) };
    let base = match mode {
        1 => s.at as i64,
        2 => s.data.len() as i64,
        _ => 0,
    };
    s.at = (base + pos).clamp(0, s.data.len() as i64) as usize;
    if !result.is_null() {
        unsafe { *result = s.at as i64 };
    }
    RESULT_OK
}

unsafe extern "system" fn stream_tell(this: Object, pos: *mut i64) -> i32 {
    unsafe { *pos = stream(this).at as i64 };
    RESULT_OK
}

static STREAM_VTBL: StreamVtbl = StreamVtbl { unknown: Unknown { query_interface: stream_query, add_ref: kept, release: kept }, read: stream_read, write: stream_write, seek: stream_seek, tell: stream_tell };

fn new_stream(data: Vec<u8>) -> Stream {
    Stream { vtbl: &STREAM_VTBL, data, at: 0 }
}

#[repr(C)]
struct Handler {
    vtbl: *const HandlerVtbl,
    edits: Mutex<Vec<(u32, f64)>>,
}

unsafe extern "system" fn handler_query(this: Object, iid: *const Iid, out: *mut Object) -> i32 {
    unsafe {
        if *iid == FUNKNOWN || *iid == COMPONENT_HANDLER {
            *out = this;
            return RESULT_OK;
        }
        *out = std::ptr::null_mut();
    }
    NO_INTERFACE
}

unsafe extern "system" fn edit_mark(_: Object, _: u32) -> i32 {
    RESULT_OK
}

unsafe extern "system" fn perform_edit(this: Object, id: u32, value: f64) -> i32 {
    if let Ok(mut edits) = unsafe { &*(this as *const Handler) }.edits.lock() {
        edits.retain(|(p, _)| *p != id);
        edits.push((id, value));
    }
    RESULT_OK
}

unsafe extern "system" fn restart(_: Object, _: i32) -> i32 {
    RESULT_OK
}

static HANDLER_VTBL: HandlerVtbl = HandlerVtbl { unknown: Unknown { query_interface: handler_query, add_ref: kept, release: kept }, begin_edit: edit_mark, perform_edit, end_edit: edit_mark, restart_component: restart };

#[repr(C)]
struct Frame {
    vtbl: *const PlugFrameVtbl,
    window: isize,
}

unsafe extern "system" fn frame_query(this: Object, iid: *const Iid, out: *mut Object) -> i32 {
    unsafe {
        if *iid == FUNKNOWN || *iid == PLUG_FRAME {
            *out = this;
            return RESULT_OK;
        }
        *out = std::ptr::null_mut();
    }
    NO_INTERFACE
}

unsafe extern "system" fn resize_view(this: Object, view: Object, size: *mut ViewRect) -> i32 {
    unsafe {
        let frame = &*(this as *const Frame);
        let r = &*size;
        crate::editor::resize(windows::Win32::Foundation::HWND(frame.window as *mut c_void), (r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32);
        (vtable::<PlugViewVtbl>(view).on_size)(view, size);
    }
    RESULT_OK
}

static FRAME_VTBL: PlugFrameVtbl = PlugFrameVtbl { unknown: Unknown { query_interface: frame_query, add_ref: kept, release: kept }, resize_view };

struct Editor {
    view: Object,
    frame: Box<Frame>,
    window: crate::editor::EditorWindow,
}

/// A VST3 audio effect made from a file, processing stereo sound.
pub struct Vst3 {
    path: PathBuf,
    component: Object,
    processor: Object,
    controller: Object,
    separate: bool,
    connected: Option<(Object, Object)>,
    pending: Vec<(u32, f64)>,
    handler: Box<Handler>,
    editor: Option<Editor>,
}

impl Vst3 {
    /// Makes the effect with class id `cid` (as `describe` gives it) from the `.vst3`
    /// at `path`, at `rate`.
    pub fn open(path: &Path, cid: &str, rate: f64) -> Result<Vst3, String> {
        let factory = factory_of(path)?;
        let made = unsafe { Self::make(path, factory, cid, rate) };
        if made.is_err() {
            let_go(path);
        }
        made
    }

    unsafe fn make(path: &Path, factory: Object, cid: &str, rate: f64) -> Result<Vst3, String> {
        unsafe {
            let class = cid_from(cid).ok_or_else(|| format!("{cid} is not a class id"))?;
            let f = vtable::<FactoryVtbl>(factory);
            let mut component: Object = std::ptr::null_mut();
            if (f.create_instance)(factory, class.as_ptr().cast(), COMPONENT.as_ptr().cast(), &mut component) != RESULT_OK || component.is_null() {
                return Err("The plugin could not be made".to_owned());
            }
            let c = vtable::<ComponentVtbl>(component);
            if (c.initialize)(component, host()) != RESULT_OK {
                release(component);
                return Err("The plugin would not start".to_owned());
            }
            let handler = Box::new(Handler { vtbl: &HANDLER_VTBL, edits: Mutex::new(Vec::new()) });
            let mut made = Vst3 { path: path.to_path_buf(), component, processor: std::ptr::null_mut(), controller: std::ptr::null_mut(), separate: false, connected: None, pending: Vec::new(), handler, editor: None };
            made.processor = query(component, &AUDIO_PROCESSOR).ok_or_else(|| "The plugin does not process sound".to_owned())?;
            match query(component, &EDIT_CONTROLLER) {
                Some(controller) => made.controller = controller,
                None => {
                    let mut controller_cid: Iid = [0; 16];
                    if (c.get_controller_class_id)(component, &mut controller_cid) == RESULT_OK && controller_cid != [0; 16] {
                        let mut controller: Object = std::ptr::null_mut();
                        if (f.create_instance)(factory, controller_cid.as_ptr().cast(), EDIT_CONTROLLER.as_ptr().cast(), &mut controller) == RESULT_OK && !controller.is_null() {
                            (vtable::<ControllerVtbl>(controller).initialize)(controller, host());
                            made.controller = controller;
                            made.separate = true;
                            if let (Some(a), Some(b)) = (query(component, &CONNECTION_POINT), query(controller, &CONNECTION_POINT)) {
                                (vtable::<ConnectionVtbl>(a).connect)(a, b);
                                (vtable::<ConnectionVtbl>(b).connect)(b, a);
                                made.connected = Some((a, b));
                            }
                        }
                    }
                }
            }
            let ins = (c.get_bus_count)(component, AUDIO, INPUT);
            if ins > 0 {
                (c.activate_bus)(component, AUDIO, INPUT, 0, 1);
            }
            if (c.get_bus_count)(component, AUDIO, OUTPUT) < 1 {
                return Err("The plugin has no sound out".to_owned());
            }
            (c.activate_bus)(component, AUDIO, OUTPUT, 0, 1);
            let p = vtable::<ProcessorVtbl>(made.processor);
            let (mut input, mut output) = (STEREO, STEREO);
            (p.set_bus_arrangements)(made.processor, &mut input, i32::from(ins > 0), &mut output, 1);
            let mut setup = ProcessSetup { process_mode: 0, symbolic_sample_size: 0, max_samples_per_block: MAX_BLOCK as i32, sample_rate: rate };
            if (p.setup_processing)(made.processor, &mut setup) != RESULT_OK {
                return Err(format!("The plugin would not run at {rate} Hz"));
            }
            (c.set_active)(component, 1);
            (p.set_processing)(made.processor, 1);
            if !made.controller.is_null() {
                let handler: *const Handler = &*made.handler;
                (vtable::<ControllerVtbl>(made.controller).set_component_handler)(made.controller, handler.cast_mut().cast());
            }
            Ok(made)
        }
    }
}

impl Effect for Vst3 {
    fn params(&self) -> Vec<Param> {
        if self.controller.is_null() {
            return Vec::new();
        }
        unsafe {
            let e = vtable::<ControllerVtbl>(self.controller);
            (0..(e.get_parameter_count)(self.controller))
                .filter_map(|i| {
                    let mut info: ParameterInfo = std::mem::zeroed();
                    if (e.get_parameter_info)(self.controller, i, &mut info) != RESULT_OK || info.flags & (PARAM_READ_ONLY | PARAM_HIDDEN | PARAM_PROGRAM_CHANGE) != 0 {
                        return None;
                    }
                    Some(Param { id: info.id, name: wide(&info.title), min: 0.0, max: 1.0, value: (e.get_param_normalized)(self.controller, info.id) })
                })
                .collect()
        }
    }

    fn set(&mut self, id: u32, value: f64) {
        self.pending.retain(|(p, _)| *p != id);
        self.pending.push((id, value));
        if !self.controller.is_null() {
            unsafe { (vtable::<ControllerVtbl>(self.controller).set_param_normalized)(self.controller, id, value) };
        }
    }

    fn process(&mut self, sound: &mut [[f32; 2]]) {
        let mut input = [vec![0.0f32; MAX_BLOCK], vec![0.0f32; MAX_BLOCK]];
        let mut output = [vec![0.0f32; MAX_BLOCK], vec![0.0f32; MAX_BLOCK]];
        let mut flush: [[f32; 2]; 0] = [];
        let blocks: Vec<&mut [[f32; 2]]> = if sound.is_empty() { vec![&mut flush[..]] } else { sound.chunks_mut(MAX_BLOCK).collect() };
        for block in blocks {
            for (i, frame) in block.iter().enumerate() {
                (input[0][i], input[1][i]) = (frame[0], frame[1]);
            }
            let mut changes_in = Changes { vtbl: &CHANGES_VTBL, queues: self.pending.drain(..).map(|(id, value)| Box::new(Queue { vtbl: &QUEUE_VTBL, id, points: vec![(0, value)] })).collect() };
            let mut changes_out = Changes { vtbl: &CHANGES_VTBL, queues: Vec::new() };
            let mut in_channels = [input[0].as_mut_ptr(), input[1].as_mut_ptr()];
            let mut out_channels = [output[0].as_mut_ptr(), output[1].as_mut_ptr()];
            let mut ins = AudioBusBuffers { num_channels: 2, silence_flags: 0, channel_buffers32: in_channels.as_mut_ptr() };
            let mut outs = AudioBusBuffers { num_channels: 2, silence_flags: 0, channel_buffers32: out_channels.as_mut_ptr() };
            let mut data = ProcessData {
                process_mode: 0,
                symbolic_sample_size: 0,
                num_samples: block.len() as i32,
                num_inputs: 1,
                num_outputs: 1,
                inputs: &mut ins,
                outputs: &mut outs,
                input_parameter_changes: (&mut changes_in as *mut Changes).cast(),
                output_parameter_changes: (&mut changes_out as *mut Changes).cast(),
                input_events: std::ptr::null_mut(),
                output_events: std::ptr::null_mut(),
                process_context: std::ptr::null_mut(),
            };
            let status = unsafe { (vtable::<ProcessorVtbl>(self.processor).process)(self.processor, &mut data) };
            if status == RESULT_OK {
                for (i, frame) in block.iter_mut().enumerate() {
                    *frame = [output[0][i], output[1][i]];
                }
            }
        }
    }

    fn reset(&mut self) {
        unsafe {
            let p = vtable::<ProcessorVtbl>(self.processor);
            (p.set_processing)(self.processor, 0);
            (p.set_processing)(self.processor, 1);
        }
    }

    fn save_state(&mut self) -> Option<Vec<u8>> {
        self.idle();
        let mut component = new_stream(Vec::new());
        let mut controller = new_stream(Vec::new());
        unsafe {
            if (vtable::<ComponentVtbl>(self.component).get_state)(self.component, (&mut component as *mut Stream).cast()) != RESULT_OK {
                return None;
            }
            if !self.controller.is_null() {
                (vtable::<ControllerVtbl>(self.controller).get_state)(self.controller, (&mut controller as *mut Stream).cast());
            }
        }
        let mut blob = (component.data.len() as u32).to_le_bytes().to_vec();
        blob.extend(component.data);
        blob.extend(controller.data);
        Some(blob)
    }

    fn load_state(&mut self, state: &[u8]) -> bool {
        let Some(head) = state.get(..4) else { return false };
        let split = (4 + u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize).min(state.len());
        let (component, controller) = (state[4..split].to_vec(), state[split..].to_vec());
        unsafe {
            let mut stream = new_stream(component.clone());
            let loaded = (vtable::<ComponentVtbl>(self.component).set_state)(self.component, (&mut stream as *mut Stream).cast()) == RESULT_OK;
            if !self.controller.is_null() {
                let e = vtable::<ControllerVtbl>(self.controller);
                let mut again = new_stream(component);
                (e.set_component_state)(self.controller, (&mut again as *mut Stream).cast());
                if !controller.is_empty() {
                    let mut own = new_stream(controller);
                    (e.set_state)(self.controller, (&mut own as *mut Stream).cast());
                }
            }
            loaded
        }
    }

    fn open_editor(&mut self, title: &str) -> Result<(), String> {
        if self.editor.is_some() {
            return Ok(());
        }
        if self.controller.is_null() {
            return Err("This plugin has no window of its own".to_owned());
        }
        unsafe {
            let view = (vtable::<ControllerVtbl>(self.controller).create_view)(self.controller, c"editor".as_ptr());
            if view.is_null() {
                return Err("This plugin has no window of its own".to_owned());
            }
            let v = vtable::<PlugViewVtbl>(view);
            if (v.is_platform_type_supported)(view, c"HWND".as_ptr()) != RESULT_OK {
                release(view);
                return Err("This plugin's window cannot be put in one of ours".to_owned());
            }
            let mut size = ViewRect { left: 0, top: 0, right: 640, bottom: 400 };
            (v.get_size)(view, &mut size);
            let window = crate::editor::EditorWindow::new(title, (size.right - size.left).max(1) as u32, (size.bottom - size.top).max(1) as u32)?;
            let frame = Box::new(Frame { vtbl: &FRAME_VTBL, window: window.handle().0 as isize });
            (v.set_frame)(view, (&*frame as *const Frame).cast_mut().cast());
            if (v.attached)(view, window.handle().0, c"HWND".as_ptr()) != RESULT_OK {
                (v.set_frame)(view, std::ptr::null_mut());
                release(view);
                return Err("This plugin's window cannot be put in one of ours".to_owned());
            }
            window.show();
            self.editor = Some(Editor { view, frame, window });
        }
        Ok(())
    }

    fn editor_closed(&self) -> bool {
        self.editor.as_ref().is_none_or(|e| e.window.closed())
    }

    fn close_editor(&mut self) {
        let Some(editor) = self.editor.take() else { return };
        unsafe {
            let v = vtable::<PlugViewVtbl>(editor.view);
            (v.removed)(editor.view);
            (v.set_frame)(editor.view, std::ptr::null_mut());
            release(editor.view);
        }
        drop(editor.frame);
        drop(editor.window);
    }

    fn idle(&mut self) {
        let edits: Vec<(u32, f64)> = self.handler.edits.lock().map(|mut e| std::mem::take(&mut *e)).unwrap_or_default();
        if edits.is_empty() {
            return;
        }
        self.pending.extend(edits);
        self.process(&mut []);
    }
}

impl Drop for Vst3 {
    fn drop(&mut self) {
        self.close_editor();
        unsafe {
            if !self.processor.is_null() {
                (vtable::<ProcessorVtbl>(self.processor).set_processing)(self.processor, 0);
                (vtable::<ComponentVtbl>(self.component).set_active)(self.component, 0);
            }
            if let Some((a, b)) = self.connected.take() {
                (vtable::<ConnectionVtbl>(a).disconnect)(a, b);
                (vtable::<ConnectionVtbl>(b).disconnect)(b, a);
                release(a);
                release(b);
            }
            if self.separate {
                (vtable::<ControllerVtbl>(self.controller).terminate)(self.controller);
            }
            release(self.controller);
            release(self.processor);
            (vtable::<ComponentVtbl>(self.component).terminate)(self.component);
            release(self.component);
        }
        let_go(&self.path);
    }
}

#[cfg(test)]
pub mod gain {
    //! A VST3 plugin built into the tests: a processor and a separate controller with
    //! one parameter, the gain (0 to 2, as 0 to 1), connected to each other.
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    pub const CLASS: Iid = iid(0x1234_5678, 0x9ABC_DEF0, 0x0F1E_2D3C, 0x4B5A_6978);
    pub const CONTROLLER_CLASS: Iid = iid(0x8765_4321, 0x0FED_CBA9, 0xC3D2_E1F0, 0x8796_A5B4);

    #[repr(C)]
    struct Processor {
        component: *const ComponentVtbl,
        processor: *const ProcessorVtbl,
        connection: *const ConnectionVtbl,
        refs: AtomicU32,
        gain: f64,
        partner: Object,
    }

    #[repr(C)]
    struct Controller {
        controller: *const ControllerVtbl,
        connection: *const ConnectionVtbl,
        refs: AtomicU32,
        gain: f64,
    }

    unsafe fn processor_of(this: Object, field: usize) -> *mut Processor {
        unsafe { (this as *mut u8).sub(field * size_of::<usize>()) as *mut Processor }
    }

    unsafe fn controller_of(this: Object, field: usize) -> *mut Controller {
        unsafe { (this as *mut u8).sub(field * size_of::<usize>()) as *mut Controller }
    }

    unsafe fn processor_query(p: *mut Processor, iid: *const Iid, out: *mut Object) -> i32 {
        unsafe {
            let field: Option<usize> = match *iid {
                i if i == FUNKNOWN || i == PLUGIN_BASE || i == COMPONENT => Some(0),
                i if i == AUDIO_PROCESSOR => Some(1),
                i if i == CONNECTION_POINT => Some(2),
                _ => None,
            };
            let Some(field) = field else {
                *out = std::ptr::null_mut();
                return NO_INTERFACE;
            };
            (*p).refs.fetch_add(1, Ordering::Relaxed);
            *out = (p as *mut u8).add(field * size_of::<usize>()).cast();
            RESULT_OK
        }
    }

    unsafe fn processor_release(p: *mut Processor) -> u32 {
        let left = unsafe { (*p).refs.fetch_sub(1, Ordering::Relaxed) } - 1;
        if left == 0 {
            drop(unsafe { Box::from_raw(p) });
        }
        left
    }

    macro_rules! processor_unknown {
        ($field:expr) => {{
            unsafe extern "system" fn q(this: Object, iid: *const Iid, out: *mut Object) -> i32 {
                unsafe { processor_query(processor_of(this, $field), iid, out) }
            }
            unsafe extern "system" fn a(this: Object) -> u32 {
                unsafe { (*processor_of(this, $field)).refs.fetch_add(1, Ordering::Relaxed) + 1 }
            }
            unsafe extern "system" fn r(this: Object) -> u32 {
                unsafe { processor_release(processor_of(this, $field)) }
            }
            Unknown { query_interface: q, add_ref: a, release: r }
        }};
    }

    unsafe extern "system" fn ok_with(_: Object, _: Object) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn ok(_: Object) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn controller_id(_: Object, cid: *mut Iid) -> i32 {
        unsafe { *cid = CONTROLLER_CLASS };
        RESULT_OK
    }
    unsafe extern "system" fn io_mode(_: Object, _: i32) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn bus_count(_: Object, media: i32, _: i32) -> i32 {
        i32::from(media == AUDIO)
    }
    unsafe extern "system" fn bus_info(_: Object, _: i32, _: i32, _: i32, _: *mut BusInfo) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn routing(_: Object, _: *mut c_void, _: *mut c_void) -> i32 {
        NOT_IMPLEMENTED
    }
    unsafe extern "system" fn activate_bus(_: Object, _: i32, _: i32, _: i32, _: u8) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn set_active(_: Object, _: u8) -> i32 {
        RESULT_OK
    }

    unsafe extern "system" fn component_get_state(this: Object, s: Object) -> i32 {
        unsafe {
            let gain = (*processor_of(this, 0)).gain.to_le_bytes();
            let mut written = 0;
            (vtable::<StreamVtbl>(s).write)(s, gain.as_ptr().cast(), 8, &mut written);
        }
        RESULT_OK
    }
    unsafe extern "system" fn component_set_state(this: Object, s: Object) -> i32 {
        unsafe {
            let mut bytes = [0u8; 8];
            let mut read = 0;
            (vtable::<StreamVtbl>(s).read)(s, bytes.as_mut_ptr().cast(), 8, &mut read);
            (*processor_of(this, 0)).gain = f64::from_le_bytes(bytes);
        }
        RESULT_OK
    }

    static COMPONENT_VTBL: ComponentVtbl = ComponentVtbl {
        unknown: processor_unknown!(0),
        initialize: ok_with,
        terminate: ok,
        get_controller_class_id: controller_id,
        set_io_mode: io_mode,
        get_bus_count: bus_count,
        get_bus_info: bus_info,
        get_routing_info: routing,
        activate_bus,
        set_active,
        set_state: component_set_state,
        get_state: component_get_state,
    };

    unsafe extern "system" fn arrangements(_: Object, _: *mut u64, _: i32, _: *mut u64, _: i32) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn arrangement(_: Object, _: i32, _: i32, a: *mut u64) -> i32 {
        unsafe { *a = STEREO };
        RESULT_OK
    }
    unsafe extern "system" fn sample_size(_: Object, size: i32) -> i32 {
        if size == 0 { RESULT_OK } else { 1 }
    }
    unsafe extern "system" fn none(_: Object) -> u32 {
        0
    }
    unsafe extern "system" fn setup(_: Object, _: *mut ProcessSetup) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn processing(_: Object, _: u8) -> i32 {
        RESULT_OK
    }

    unsafe extern "system" fn process(this: Object, data: *mut ProcessData) -> i32 {
        unsafe {
            let p = processor_of(this, 1);
            let data = &mut *data;
            let changes = data.input_parameter_changes;
            if !changes.is_null() {
                let c = vtable::<ChangesVtbl>(changes);
                for i in 0..(c.get_parameter_count)(changes) {
                    let q = (c.get_parameter_data)(changes, i);
                    let qv = vtable::<QueueVtbl>(q);
                    let (mut offset, mut value) = (0, 0.0);
                    if (qv.get_parameter_id)(q) == 3 && (qv.get_point)(q, (qv.get_point_count)(q) - 1, &mut offset, &mut value) == RESULT_OK {
                        (*p).gain = value * 2.0;
                    }
                }
            }
            let (input, output) = (&*data.inputs, &*data.outputs);
            for ch in 0..2 {
                let from = *input.channel_buffers32.add(ch);
                let to = *output.channel_buffers32.add(ch);
                for i in 0..data.num_samples as usize {
                    *to.add(i) = *from.add(i) * (*p).gain as f32;
                }
            }
            RESULT_OK
        }
    }

    static PROCESSOR_VTBL: ProcessorVtbl = ProcessorVtbl {
        unknown: processor_unknown!(1),
        set_bus_arrangements: arrangements,
        get_bus_arrangement: arrangement,
        can_process_sample_size: sample_size,
        get_latency_samples: none,
        setup_processing: setup,
        set_processing: processing,
        process,
        get_tail_samples: none,
    };

    unsafe extern "system" fn processor_connect(this: Object, other: Object) -> i32 {
        unsafe { (*processor_of(this, 2)).partner = other };
        RESULT_OK
    }
    unsafe extern "system" fn processor_disconnect(this: Object, _: Object) -> i32 {
        unsafe { (*processor_of(this, 2)).partner = std::ptr::null_mut() };
        RESULT_OK
    }
    unsafe extern "system" fn notify(_: Object, _: Object) -> i32 {
        RESULT_OK
    }

    static PROCESSOR_CONNECTION_VTBL: ConnectionVtbl = ConnectionVtbl { unknown: processor_unknown!(2), connect: processor_connect, disconnect: processor_disconnect, notify };

    unsafe fn controller_query(c: *mut Controller, iid: *const Iid, out: *mut Object) -> i32 {
        unsafe {
            let field: Option<usize> = match *iid {
                i if i == FUNKNOWN || i == PLUGIN_BASE || i == EDIT_CONTROLLER => Some(0),
                i if i == CONNECTION_POINT => Some(1),
                _ => None,
            };
            let Some(field) = field else {
                *out = std::ptr::null_mut();
                return NO_INTERFACE;
            };
            (*c).refs.fetch_add(1, Ordering::Relaxed);
            *out = (c as *mut u8).add(field * size_of::<usize>()).cast();
            RESULT_OK
        }
    }

    unsafe fn controller_release(c: *mut Controller) -> u32 {
        let left = unsafe { (*c).refs.fetch_sub(1, Ordering::Relaxed) } - 1;
        if left == 0 {
            drop(unsafe { Box::from_raw(c) });
        }
        left
    }

    macro_rules! controller_unknown {
        ($field:expr) => {{
            unsafe extern "system" fn q(this: Object, iid: *const Iid, out: *mut Object) -> i32 {
                unsafe { controller_query(controller_of(this, $field), iid, out) }
            }
            unsafe extern "system" fn a(this: Object) -> u32 {
                unsafe { (*controller_of(this, $field)).refs.fetch_add(1, Ordering::Relaxed) + 1 }
            }
            unsafe extern "system" fn r(this: Object) -> u32 {
                unsafe { controller_release(controller_of(this, $field)) }
            }
            Unknown { query_interface: q, add_ref: a, release: r }
        }};
    }

    unsafe extern "system" fn count(_: Object) -> i32 {
        1
    }
    unsafe extern "system" fn info(_: Object, index: i32, info: *mut ParameterInfo) -> i32 {
        if index != 0 {
            return 1;
        }
        unsafe {
            (*info).id = 3;
            for (i, c) in "Gain".encode_utf16().enumerate() {
                (*info).title[i] = c;
            }
            (*info).default_normalized_value = 0.5;
            (*info).flags = 1;
        }
        RESULT_OK
    }
    unsafe extern "system" fn to_string(_: Object, _: u32, _: f64, _: *mut u16) -> i32 {
        NOT_IMPLEMENTED
    }
    unsafe extern "system" fn from_string(_: Object, _: u32, _: *const u16, _: *mut f64) -> i32 {
        NOT_IMPLEMENTED
    }
    unsafe extern "system" fn same(_: Object, _: u32, value: f64) -> f64 {
        value
    }
    unsafe extern "system" fn normalized(this: Object, _: u32) -> f64 {
        unsafe { (*controller_of(this, 0)).gain }
    }
    unsafe extern "system" fn set_normalized(this: Object, _: u32, value: f64) -> i32 {
        unsafe { (*controller_of(this, 0)).gain = value };
        RESULT_OK
    }
    unsafe extern "system" fn view(_: Object, _: *const c_char) -> Object {
        std::ptr::null_mut()
    }

    unsafe extern "system" fn controller_component_state(this: Object, s: Object) -> i32 {
        unsafe {
            let mut bytes = [0u8; 8];
            let mut read = 0;
            (vtable::<StreamVtbl>(s).read)(s, bytes.as_mut_ptr().cast(), 8, &mut read);
            (*controller_of(this, 0)).gain = f64::from_le_bytes(bytes) / 2.0;
        }
        RESULT_OK
    }

    static CONTROLLER_VTBL: ControllerVtbl = ControllerVtbl {
        unknown: controller_unknown!(0),
        initialize: ok_with,
        terminate: ok,
        set_component_state: controller_component_state,
        set_state: ok_with,
        get_state: ok_with,
        get_parameter_count: count,
        get_parameter_info: info,
        get_param_string_by_value: to_string,
        get_param_value_by_string: from_string,
        normalized_param_to_plain: same,
        plain_param_to_normalized: same,
        get_param_normalized: normalized,
        set_param_normalized: set_normalized,
        set_component_handler: ok_with,
        create_view: view,
    };

    unsafe extern "system" fn connected(_: Object, _: Object) -> i32 {
        RESULT_OK
    }

    static CONTROLLER_CONNECTION_VTBL: ConnectionVtbl = ConnectionVtbl { unknown: controller_unknown!(1), connect: connected, disconnect: connected, notify };

    unsafe extern "system" fn factory_info(_: Object, _: *mut PFactoryInfo) -> i32 {
        RESULT_OK
    }
    unsafe extern "system" fn classes(_: Object) -> i32 {
        2
    }
    unsafe extern "system" fn class_info(_: Object, index: i32, info: *mut PClassInfo) -> i32 {
        let (cid, category, name) = match index {
            0 => (CLASS, "Audio Module Class", "Test Gain"),
            1 => (CONTROLLER_CLASS, "Component Controller Class", "Test Gain Controller"),
            _ => return 1,
        };
        unsafe {
            (*info).cid = cid;
            for (i, b) in category.bytes().enumerate() {
                (*info).category[i] = b as c_char;
            }
            for (i, b) in name.bytes().enumerate() {
                (*info).name[i] = b as c_char;
            }
        }
        RESULT_OK
    }
    unsafe extern "system" fn create(_: Object, cid: *const c_char, iid: *const c_char, out: *mut Object) -> i32 {
        unsafe {
            let cid = *(cid as *const Iid);
            if cid == CLASS {
                let made = Box::into_raw(Box::new(Processor { component: &COMPONENT_VTBL, processor: &PROCESSOR_VTBL, connection: &PROCESSOR_CONNECTION_VTBL, refs: AtomicU32::new(1), gain: 1.0, partner: std::ptr::null_mut() }));
                let found = processor_query(made, iid as *const Iid, out);
                processor_release(made);
                return found;
            }
            if cid == CONTROLLER_CLASS {
                let made = Box::into_raw(Box::new(Controller { controller: &CONTROLLER_VTBL, connection: &CONTROLLER_CONNECTION_VTBL, refs: AtomicU32::new(1), gain: 0.5 }));
                let found = controller_query(made, iid as *const Iid, out);
                controller_release(made);
                return found;
            }
            *out = std::ptr::null_mut();
            1
        }
    }

    static FACTORY_VTBL: FactoryVtbl = FactoryVtbl { unknown: Unknown { query_interface: only_unknown, add_ref: kept, release: kept }, get_factory_info: factory_info, count_classes: classes, get_class_info: class_info, create_instance: create };

    #[repr(C)]
    struct Factory {
        vtbl: *const FactoryVtbl,
    }
    struct SyncFactory(Factory);
    unsafe impl Sync for SyncFactory {}
    static FACTORY: SyncFactory = SyncFactory(Factory { vtbl: &FACTORY_VTBL });

    /// Makes the test plugin loadable as if it were the `.vst3` at `path`.
    pub fn install(path: &Path) {
        register(path, (&FACTORY.0 as *const Factory).cast_mut().cast());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_ids_are_laid_out_as_on_windows() {
        assert_eq!(cid_text(&COMPONENT), "31FF31E8D5F20143928EBBEE25697802");
        assert_eq!(cid_from(&cid_text(&EDIT_CONTROLLER)), Some(EDIT_CONTROLLER));
        assert_eq!(binary_of(Path::new("no/such/Effect.vst3")), PathBuf::from("no/such/Effect.vst3"));
    }

    #[test]
    fn a_vst3_effect_is_listed_set_and_run_with_its_own_controller() {
        let file = Path::new("built-in/test-gain.vst3");
        gain::install(file);
        let listed = describe(file).unwrap();
        assert_eq!(listed, [(cid_text(&gain::CLASS), "Test Gain".to_owned())]);
        let mut effect = Vst3::open(file, &listed[0].0, 48_000.0).unwrap();
        assert!(effect.separate && effect.connected.is_some(), "its controller is made and connected");
        assert_eq!(effect.params(), [Param { id: 3, name: "Gain".to_owned(), min: 0.0, max: 1.0, value: 0.5 }]);
        effect.set(3, 0.25);
        assert_eq!(effect.params()[0].value, 0.25, "the controller hears it too");
        let mut sound = vec![[0.8f32, -0.4]; 700];
        effect.process(&mut sound);
        assert!(sound.iter().all(|f| (f[0] - 0.4).abs() < 1e-6 && (f[1] + 0.2).abs() < 1e-6), "{:?}", sound[0]);
        let saved = effect.save_state().expect("its component keeps its gain");
        drop(effect);
        let mut again = Vst3::open(file, &listed[0].0, 48_000.0).unwrap();
        assert!(again.load_state(&saved));
        assert_eq!(again.params()[0].value, 0.25, "its controller hears the component's state");
        let mut sound = vec![[1.0f32, 1.0]; 4];
        again.process(&mut sound);
        assert_eq!(sound[0], [0.5, 0.5], "and the component plays with it");
        unsafe { perform_edit((&*again.handler as *const Handler).cast_mut().cast(), 3, 1.0) };
        again.idle();
        let mut sound = vec![[1.0f32, 1.0]; 4];
        again.process(&mut sound);
        assert_eq!(sound[0], [2.0, 2.0], "an edit made in its window reaches the component");
        assert!(again.editor_closed() && again.open_editor("Test").is_err(), "it has no window, and says so");
        drop(again);
        assert!(Vst3::open(file, "00", 48_000.0).is_err());
    }
}
