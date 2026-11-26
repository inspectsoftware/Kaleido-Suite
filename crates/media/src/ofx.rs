//! Video effects from OpenFX plugins, run on a clip's pictures before they are drawn.
//!
//! The suites, structures and names below follow the OpenFX 1.4 C API
//! (<https://openeffects.org>), which plugins are built against. Its variadic
//! parameter functions are declared with fixed arguments: on 64-bit Windows a variadic
//! call passes its arguments where a fixed one would, floating-point values also in
//! the integer registers.
use crate::{filters::Filter, plugins::Param};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{HSTRING, s},
};

pub type Status = i32;
pub const OK: Status = 0;
pub const FAILED: Status = 1;
pub const ERR_UNKNOWN: Status = 3;
pub const ERR_BAD_HANDLE: Status = 9;
pub const ERR_BAD_INDEX: Status = 10;
pub const REPLY_DEFAULT: Status = 14;

pub const FILTER_CONTEXT: &str = "OfxImageEffectContextFilter";
pub const GENERAL_CONTEXT: &str = "OfxImageEffectContextGeneral";
const FRAME_RATE: f64 = 30.0;

#[derive(Clone, Debug)]
enum Value {
    Ptr(Vec<usize>),
    Str(Vec<CString>),
    Dbl(Vec<f64>),
    Int(Vec<i32>),
}

/// An OpenFX property set: named values, each a list of one type.
#[derive(Clone, Debug, Default)]
pub struct Props {
    values: HashMap<String, Value>,
}

impl Props {
    pub fn strs(&mut self, key: &str, values: &[&str]) -> &mut Self {
        self.values.insert(key.to_owned(), Value::Str(values.iter().map(|v| CString::new(*v).unwrap_or_default()).collect()));
        self
    }

    pub fn ints(&mut self, key: &str, values: &[i32]) -> &mut Self {
        self.values.insert(key.to_owned(), Value::Int(values.to_vec()));
        self
    }

    pub fn dbls(&mut self, key: &str, values: &[f64]) -> &mut Self {
        self.values.insert(key.to_owned(), Value::Dbl(values.to_vec()));
        self
    }

    pub fn ptr(&mut self, key: &str, value: *mut c_void) -> &mut Self {
        self.values.insert(key.to_owned(), Value::Ptr(vec![value as usize]));
        self
    }

    pub fn text(&self, key: &str) -> Vec<String> {
        match self.values.get(key) {
            Some(Value::Str(v)) => v.iter().map(|s| s.to_string_lossy().into_owned()).collect(),
            _ => Vec::new(),
        }
    }

    /// The numbers under `key`, whether kept as whole numbers or not.
    pub fn numbers(&self, key: &str) -> Vec<f64> {
        match self.values.get(key) {
            Some(Value::Dbl(v)) => v.clone(),
            Some(Value::Int(v)) => v.iter().map(|i| f64::from(*i)).collect(),
            _ => Vec::new(),
        }
    }
}

fn key(name: *const c_char) -> String {
    if name.is_null() { String::new() } else { unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned() }
}

unsafe fn props<'a>(handle: *mut c_void) -> Option<&'a mut Props> {
    unsafe { (handle as *mut Props).as_mut() }
}

macro_rules! setter {
    ($name:ident, $t:ty, $variant:ident, $convert:expr, $empty:expr) => {
        unsafe extern "C" fn $name(handle: *mut c_void, property: *const c_char, index: i32, value: $t) -> Status {
            let Some(set) = (unsafe { props(handle) }) else { return ERR_BAD_HANDLE };
            let index = index.max(0) as usize;
            let entry = set.values.entry(key(property)).or_insert(Value::$variant(Vec::new()));
            if !matches!(entry, Value::$variant(_)) {
                *entry = Value::$variant(Vec::new());
            }
            if let Value::$variant(list) = entry {
                if list.len() <= index {
                    list.resize(index + 1, $empty);
                }
                list[index] = $convert(value);
            }
            OK
        }
    };
}

setter!(set_pointer, *mut c_void, Ptr, |v: *mut c_void| v as usize, 0);
setter!(set_string, *const c_char, Str, |v: *const c_char| CString::new(key(v)).unwrap_or_default(), CString::default());
setter!(set_double, f64, Dbl, |v: f64| v, 0.0);
setter!(set_int, i32, Int, |v: i32| v, 0);

macro_rules! setter_n {
    ($name:ident, $one:ident, $t:ty) => {
        unsafe extern "C" fn $name(handle: *mut c_void, property: *const c_char, count: i32, values: *const $t) -> Status {
            for i in 0..count.max(0) {
                let found = unsafe { $one(handle, property, i, *values.add(i as usize)) };
                if found != OK {
                    return found;
                }
            }
            OK
        }
    };
}

setter_n!(set_pointer_n, set_pointer, *mut c_void);
setter_n!(set_string_n, set_string, *const c_char);
setter_n!(set_double_n, set_double, f64);
setter_n!(set_int_n, set_int, i32);

unsafe extern "C" fn get_pointer(handle: *mut c_void, property: *const c_char, index: i32, out: *mut *mut c_void) -> Status {
    let Some(set) = (unsafe { props(handle) }) else { return ERR_BAD_HANDLE };
    match set.values.get(&key(property)) {
        Some(Value::Ptr(v)) => match v.get(index.max(0) as usize) {
            Some(p) => {
                unsafe { *out = *p as *mut c_void };
                OK
            }
            None => ERR_BAD_INDEX,
        },
        _ => ERR_UNKNOWN,
    }
}

unsafe extern "C" fn get_string(handle: *mut c_void, property: *const c_char, index: i32, out: *mut *const c_char) -> Status {
    let Some(set) = (unsafe { props(handle) }) else { return ERR_BAD_HANDLE };
    match set.values.get(&key(property)) {
        Some(Value::Str(v)) => match v.get(index.max(0) as usize) {
            Some(s) => {
                unsafe { *out = s.as_ptr() };
                OK
            }
            None => ERR_BAD_INDEX,
        },
        _ => ERR_UNKNOWN,
    }
}

unsafe extern "C" fn get_double(handle: *mut c_void, property: *const c_char, index: i32, out: *mut f64) -> Status {
    let Some(set) = (unsafe { props(handle) }) else { return ERR_BAD_HANDLE };
    match set.values.get(&key(property)) {
        Some(Value::Dbl(v)) => v.get(index.max(0) as usize).map_or(ERR_BAD_INDEX, |d| {
            unsafe { *out = *d };
            OK
        }),
        Some(Value::Int(v)) => v.get(index.max(0) as usize).map_or(ERR_BAD_INDEX, |d| {
            unsafe { *out = f64::from(*d) };
            OK
        }),
        _ => ERR_UNKNOWN,
    }
}

unsafe extern "C" fn get_int(handle: *mut c_void, property: *const c_char, index: i32, out: *mut i32) -> Status {
    let Some(set) = (unsafe { props(handle) }) else { return ERR_BAD_HANDLE };
    match set.values.get(&key(property)) {
        Some(Value::Int(v)) => v.get(index.max(0) as usize).map_or(ERR_BAD_INDEX, |d| {
            unsafe { *out = *d };
            OK
        }),
        Some(Value::Dbl(v)) => v.get(index.max(0) as usize).map_or(ERR_BAD_INDEX, |d| {
            unsafe { *out = *d as i32 };
            OK
        }),
        _ => ERR_UNKNOWN,
    }
}

macro_rules! getter_n {
    ($name:ident, $one:ident, $t:ty) => {
        unsafe extern "C" fn $name(handle: *mut c_void, property: *const c_char, count: i32, out: *mut $t) -> Status {
            for i in 0..count.max(0) {
                let found = unsafe { $one(handle, property, i, out.add(i as usize)) };
                if found != OK {
                    return found;
                }
            }
            OK
        }
    };
}

getter_n!(get_pointer_n, get_pointer, *mut c_void);
getter_n!(get_string_n, get_string, *const c_char);
getter_n!(get_double_n, get_double, f64);
getter_n!(get_int_n, get_int, i32);

unsafe extern "C" fn reset(handle: *mut c_void, property: *const c_char) -> Status {
    let Some(set) = (unsafe { props(handle) }) else { return ERR_BAD_HANDLE };
    set.values.remove(&key(property));
    OK
}

unsafe extern "C" fn get_dimension(handle: *mut c_void, property: *const c_char, count: *mut i32) -> Status {
    let Some(set) = (unsafe { props(handle) }) else { return ERR_BAD_HANDLE };
    let n = match set.values.get(&key(property)) {
        Some(Value::Ptr(v)) => v.len(),
        Some(Value::Str(v)) => v.len(),
        Some(Value::Dbl(v)) => v.len(),
        Some(Value::Int(v)) => v.len(),
        None => return ERR_UNKNOWN,
    };
    unsafe { *count = n as i32 };
    OK
}

#[repr(C)]
pub struct PropertySuite {
    pub set_pointer: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut c_void) -> Status,
    pub set_string: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *const c_char) -> Status,
    pub set_double: unsafe extern "C" fn(*mut c_void, *const c_char, i32, f64) -> Status,
    pub set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i32, i32) -> Status,
    pub set_pointer_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *const *mut c_void) -> Status,
    pub set_string_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *const *const c_char) -> Status,
    pub set_double_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *const f64) -> Status,
    pub set_int_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *const i32) -> Status,
    pub get_pointer: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut *mut c_void) -> Status,
    pub get_string: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut *const c_char) -> Status,
    pub get_double: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut f64) -> Status,
    pub get_int: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut i32) -> Status,
    pub get_pointer_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut *mut c_void) -> Status,
    pub get_string_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut *const c_char) -> Status,
    pub get_double_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut f64) -> Status,
    pub get_int_n: unsafe extern "C" fn(*mut c_void, *const c_char, i32, *mut i32) -> Status,
    pub reset: unsafe extern "C" fn(*mut c_void, *const c_char) -> Status,
    pub get_dimension: unsafe extern "C" fn(*mut c_void, *const c_char, *mut i32) -> Status,
}

pub static PROPERTY_SUITE: PropertySuite = PropertySuite {
    set_pointer,
    set_string,
    set_double,
    set_int,
    set_pointer_n,
    set_string_n,
    set_double_n,
    set_int_n,
    get_pointer,
    get_string,
    get_double,
    get_int,
    get_pointer_n,
    get_string_n,
    get_double_n,
    get_int_n,
    reset,
    get_dimension,
};

/// A parameter of an effect: its type, name, properties and current values.
pub struct OfxParam {
    kind: String,
    name: String,
    props: Box<Props>,
    values: Vec<f64>,
    text: CString,
}

impl OfxParam {
    fn dimensions(&self) -> usize {
        match self.kind.as_str() {
            "OfxParamTypeDouble2D" | "OfxParamTypeInteger2D" => 2,
            "OfxParamTypeDouble3D" | "OfxParamTypeInteger3D" | "OfxParamTypeRGB" => 3,
            "OfxParamTypeRGBA" => 4,
            _ => 1,
        }
    }

    fn whole(&self) -> bool {
        matches!(self.kind.as_str(), "OfxParamTypeInteger" | "OfxParamTypeInteger2D" | "OfxParamTypeInteger3D" | "OfxParamTypeBoolean" | "OfxParamTypeChoice")
    }

    fn shown(&self) -> bool {
        !matches!(self.kind.as_str(), "OfxParamTypeString" | "OfxParamTypeCustom" | "OfxParamTypePushButton" | "OfxParamTypeGroup" | "OfxParamTypePage" | "OfxParamTypeParametric")
            && self.props.numbers("OfxParamPropSecret").first().is_none_or(|s| *s == 0.0)
    }

    fn range(&self) -> (f64, f64) {
        if self.kind == "OfxParamTypeBoolean" {
            return (0.0, 1.0);
        }
        if self.kind == "OfxParamTypeChoice" {
            return (0.0, (self.props.text("OfxParamPropChoiceOption").len().max(1) - 1) as f64);
        }
        let pick = |a: &str, b: &str| self.props.numbers(a).first().or(self.props.numbers(b).first()).copied().filter(|v| v.abs() < 1e6);
        let (lo, hi) = (pick("OfxParamPropDisplayMin", "OfxParamPropMin").unwrap_or(0.0), pick("OfxParamPropDisplayMax", "OfxParamPropMax").unwrap_or(1.0));
        if hi > lo { (lo, hi) } else { (0.0, 1.0) }
    }
}

#[derive(Default)]
pub struct ParamSet {
    params: Vec<Box<OfxParam>>,
    props: Box<Props>,
}

/// An effect's descriptor or instance, as its handle: properties, parameters, clips,
/// and while it renders, the pictures it is given and writes.
#[derive(Default)]
pub struct Effect {
    props: Box<Props>,
    params: Box<ParamSet>,
    clips: Vec<Box<Clip>>,
    images: Vec<Box<Image>>,
    frame: Option<Frame>,
}

pub struct Clip {
    name: String,
    props: Box<Props>,
    owner: *mut Effect,
}

pub struct Image {
    props: Box<Props>,
    _data: Vec<u8>,
}

struct Frame {
    width: usize,
    height: usize,
    float: bool,
    source: Vec<u8>,
    output: Vec<u8>,
}

unsafe fn effect<'a>(handle: *mut c_void) -> Option<&'a mut Effect> {
    unsafe { (handle as *mut Effect).as_mut() }
}

unsafe extern "C" fn get_property_set(handle: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(e) = (unsafe { effect(handle) }) else { return ERR_BAD_HANDLE };
    unsafe { *out = (&mut *e.props as *mut Props).cast() };
    OK
}

unsafe extern "C" fn get_param_set(handle: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(e) = (unsafe { effect(handle) }) else { return ERR_BAD_HANDLE };
    unsafe { *out = (&mut *e.params as *mut ParamSet).cast() };
    OK
}

unsafe extern "C" fn clip_define(handle: *mut c_void, name: *const c_char, out: *mut *mut c_void) -> Status {
    let Some(e) = (unsafe { effect(handle) }) else { return ERR_BAD_HANDLE };
    let owner: *mut Effect = e;
    let name = key(name);
    if !e.clips.iter().any(|c| c.name == name) {
        let mut props = Props::default();
        props.strs("OfxPropType", &["OfxTypeClip"]).strs("OfxPropName", &[&name]);
        e.clips.push(Box::new(Clip { name: name.clone(), props: Box::new(props), owner }));
    }
    let clip = e.clips.iter_mut().find(|c| c.name == name).expect("the clip was just defined");
    if !out.is_null() {
        unsafe { *out = (&mut *clip.props as *mut Props).cast() };
    }
    OK
}

unsafe extern "C" fn clip_get_handle(handle: *mut c_void, name: *const c_char, clip: *mut *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(e) = (unsafe { effect(handle) }) else { return ERR_BAD_HANDLE };
    let name = key(name);
    let Some(found) = e.clips.iter_mut().find(|c| c.name == name) else { return ERR_UNKNOWN };
    unsafe {
        *clip = (&mut **found as *mut Clip).cast();
        if !out.is_null() {
            *out = (&mut *found.props as *mut Props).cast();
        }
    }
    OK
}

unsafe extern "C" fn clip_get_property_set(clip: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(clip) = (unsafe { (clip as *mut Clip).as_mut() }) else { return ERR_BAD_HANDLE };
    unsafe { *out = (&mut *clip.props as *mut Props).cast() };
    OK
}

unsafe extern "C" fn clip_get_image(clip: *mut c_void, time: f64, _region: *const [f64; 4], out: *mut *mut c_void) -> Status {
    let Some(clip) = (unsafe { (clip as *mut Clip).as_mut() }) else { return ERR_BAD_HANDLE };
    let Some(owner) = (unsafe { clip.owner.as_mut() }) else { return ERR_BAD_HANDLE };
    let Some(frame) = owner.frame.as_mut() else { return FAILED };
    let output = clip.name == "Output";
    let mut data = if output { Vec::new() } else { frame.source.clone() };
    let pointer = if output { frame.output.as_mut_ptr() } else { data.as_mut_ptr() };
    let depth = if frame.float { "OfxBitDepthFloat" } else { "OfxBitDepthByte" };
    let row = (frame.width * 4 * if frame.float { 4 } else { 1 }) as i32;
    let bounds = [0, 0, frame.width as i32, frame.height as i32];
    let mut p = Props::default();
    p.strs("OfxPropType", &["OfxTypeImage"])
        .ptr("OfxImagePropData", pointer.cast())
        .ints("OfxImagePropBounds", &bounds)
        .ints("OfxImagePropRegionOfDefinition", &bounds)
        .ints("OfxImagePropRowBytes", &[row])
        .strs("OfxImageEffectPropPixelDepth", &[depth])
        .strs("OfxImageEffectPropComponents", &["OfxImageComponentRGBA"])
        .strs("OfxImageEffectPropPreMultiplication", &["OfxImageUnPreMultiplied"])
        .dbls("OfxImageEffectPropRenderScale", &[1.0, 1.0])
        .dbls("OfxImagePropPixelAspectRatio", &[1.0])
        .strs("OfxImagePropField", &["OfxImageFieldNone"])
        .strs("OfxImagePropUniqueIdentifier", &[&format!("{}-{time}", clip.name)])
        .dbls("OfxPropTime", &[time]);
    let mut image = Box::new(Image { props: Box::new(p), _data: data });
    unsafe { *out = (&mut *image.props as *mut Props).cast() };
    owner.images.push(image);
    OK
}

unsafe extern "C" fn clip_release_image(image: *mut c_void) -> Status {
    let gone = LIVE.with(|live| live.get());
    if let Some(owner) = unsafe { (gone as *mut Effect).as_mut() } {
        owner.images.retain(|i| (&*i.props as *const Props).cast::<c_void>() != image.cast_const());
    }
    OK
}

thread_local! {
    static LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

unsafe extern "C" fn clip_get_region(clip: *mut c_void, _time: f64, out: *mut [f64; 4]) -> Status {
    let Some(clip) = (unsafe { (clip as *mut Clip).as_mut() }) else { return ERR_BAD_HANDLE };
    let size = unsafe { clip.owner.as_ref() }.and_then(|o| o.frame.as_ref()).map_or((0.0, 0.0), |f| (f.width as f64, f.height as f64));
    unsafe { *out = [0.0, 0.0, size.0, size.1] };
    OK
}

unsafe extern "C" fn abort(_: *mut c_void) -> i32 {
    0
}

unsafe extern "C" fn image_memory_alloc(_: *mut c_void, bytes: usize, out: *mut *mut c_void) -> Status {
    unsafe { *out = Box::into_raw(Box::new(vec![0u8; bytes])).cast() };
    OK
}

unsafe extern "C" fn image_memory_free(memory: *mut c_void) -> Status {
    if !memory.is_null() {
        drop(unsafe { Box::from_raw(memory as *mut Vec<u8>) });
    }
    OK
}

unsafe extern "C" fn image_memory_lock(memory: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(block) = (unsafe { (memory as *mut Vec<u8>).as_mut() }) else { return ERR_BAD_HANDLE };
    unsafe { *out = block.as_mut_ptr().cast() };
    OK
}

unsafe extern "C" fn image_memory_unlock(_: *mut c_void) -> Status {
    OK
}

#[repr(C)]
pub struct ImageEffectSuite {
    pub get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    pub get_param_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    pub clip_define: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void) -> Status,
    pub clip_get_handle: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void, *mut *mut c_void) -> Status,
    pub clip_get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    pub clip_get_image: unsafe extern "C" fn(*mut c_void, f64, *const [f64; 4], *mut *mut c_void) -> Status,
    pub clip_release_image: unsafe extern "C" fn(*mut c_void) -> Status,
    pub clip_get_region_of_definition: unsafe extern "C" fn(*mut c_void, f64, *mut [f64; 4]) -> Status,
    pub abort: unsafe extern "C" fn(*mut c_void) -> i32,
    pub image_memory_alloc: unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> Status,
    pub image_memory_free: unsafe extern "C" fn(*mut c_void) -> Status,
    pub image_memory_lock: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    pub image_memory_unlock: unsafe extern "C" fn(*mut c_void) -> Status,
}

pub static IMAGE_EFFECT_SUITE: ImageEffectSuite = ImageEffectSuite {
    get_property_set,
    get_param_set,
    clip_define,
    clip_get_handle,
    clip_get_property_set,
    clip_get_image,
    clip_release_image,
    clip_get_region_of_definition: clip_get_region,
    abort,
    image_memory_alloc,
    image_memory_free,
    image_memory_lock,
    image_memory_unlock,
};

unsafe fn param_set<'a>(handle: *mut c_void) -> Option<&'a mut ParamSet> {
    unsafe { (handle as *mut ParamSet).as_mut() }
}

unsafe fn param<'a>(handle: *mut c_void) -> Option<&'a mut OfxParam> {
    unsafe { (handle as *mut OfxParam).as_mut() }
}

unsafe extern "C" fn param_define(set: *mut c_void, kind: *const c_char, name: *const c_char, out: *mut *mut c_void) -> Status {
    let Some(set) = (unsafe { param_set(set) }) else { return ERR_BAD_HANDLE };
    let (kind, name) = (key(kind), key(name));
    let mut p = Props::default();
    p.strs("OfxPropType", &["OfxTypeParameter"]).strs("OfxPropName", &[&name]).strs("OfxParamPropType", &[&kind]);
    set.params.push(Box::new(OfxParam { kind, name, props: Box::new(p), values: Vec::new(), text: CString::default() }));
    if !out.is_null()
        && let Some(made) = set.params.last_mut()
    {
        unsafe { *out = (&mut *made.props as *mut Props).cast() };
    }
    OK
}

unsafe extern "C" fn param_get_handle(set: *mut c_void, name: *const c_char, out: *mut *mut c_void, props_out: *mut *mut c_void) -> Status {
    let Some(set) = (unsafe { param_set(set) }) else { return ERR_BAD_HANDLE };
    let name = key(name);
    let Some(found) = set.params.iter_mut().find(|p| p.name == name) else { return ERR_UNKNOWN };
    unsafe {
        *out = (&mut **found as *mut OfxParam).cast();
        if !props_out.is_null() {
            *props_out = (&mut *found.props as *mut Props).cast();
        }
    }
    OK
}

unsafe extern "C" fn param_set_get_property_set(set: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(set) = (unsafe { param_set(set) }) else { return ERR_BAD_HANDLE };
    unsafe { *out = (&mut *set.props as *mut Props).cast() };
    OK
}

unsafe extern "C" fn param_get_property_set(handle: *mut c_void, out: *mut *mut c_void) -> Status {
    let Some(p) = (unsafe { param(handle) }) else { return ERR_BAD_HANDLE };
    unsafe { *out = (&mut *p.props as *mut Props).cast() };
    OK
}

unsafe fn write_values(p: &OfxParam, slots: [*mut c_void; 4], zero: bool) -> Status {
    if p.kind == "OfxParamTypeString" {
        if !slots[0].is_null() {
            unsafe { *(slots[0] as *mut *const c_char) = p.text.as_ptr() };
        }
        return OK;
    }
    for (i, slot) in slots.iter().take(p.dimensions()).enumerate() {
        if slot.is_null() {
            continue;
        }
        let v = if zero { 0.0 } else { p.values.get(i).copied().unwrap_or(0.0) };
        unsafe {
            if p.whole() {
                *(*slot as *mut i32) = v as i32;
            } else {
                *(*slot as *mut f64) = v;
            }
        }
    }
    OK
}

unsafe extern "C" fn param_get_value(handle: *mut c_void, a: *mut c_void, b: *mut c_void, c: *mut c_void, d: *mut c_void) -> Status {
    let Some(p) = (unsafe { param(handle) }) else { return ERR_BAD_HANDLE };
    unsafe { write_values(p, [a, b, c, d], false) }
}

unsafe extern "C" fn param_get_value_at_time(handle: *mut c_void, _time: f64, a: *mut c_void, b: *mut c_void, c: *mut c_void, d: *mut c_void) -> Status {
    let Some(p) = (unsafe { param(handle) }) else { return ERR_BAD_HANDLE };
    unsafe { write_values(p, [a, b, c, d], false) }
}

unsafe extern "C" fn param_get_derivative(handle: *mut c_void, _time: f64, a: *mut c_void, b: *mut c_void, c: *mut c_void, d: *mut c_void) -> Status {
    let Some(p) = (unsafe { param(handle) }) else { return ERR_BAD_HANDLE };
    unsafe { write_values(p, [a, b, c, d], true) }
}

unsafe extern "C" fn param_get_integral(handle: *mut c_void, _from: f64, _to: f64, a: *mut c_void, b: *mut c_void, c: *mut c_void, d: *mut c_void) -> Status {
    let Some(p) = (unsafe { param(handle) }) else { return ERR_BAD_HANDLE };
    unsafe { write_values(p, [a, b, c, d], true) }
}

fn read_values(p: &mut OfxParam, raw: [u64; 4]) -> Status {
    if p.kind == "OfxParamTypeString" {
        p.text = CString::new(key(raw[0] as *const c_char)).unwrap_or_default();
        return OK;
    }
    let dims = p.dimensions();
    let whole = p.whole();
    p.values = raw.iter().take(dims).map(|bits| if whole { f64::from(*bits as u32 as i32) } else { f64::from_bits(*bits) }).collect();
    OK
}

unsafe extern "C" fn param_set_value(handle: *mut c_void, a: u64, b: u64, c: u64, d: u64) -> Status {
    let Some(p) = (unsafe { param(handle) }) else { return ERR_BAD_HANDLE };
    read_values(p, [a, b, c, d])
}

unsafe extern "C" fn param_set_value_at_time(handle: *mut c_void, _time: f64, a: u64, b: u64, c: u64, d: u64) -> Status {
    let Some(p) = (unsafe { param(handle) }) else { return ERR_BAD_HANDLE };
    read_values(p, [a, b, c, d])
}

unsafe extern "C" fn param_get_num_keys(_: *mut c_void, count: *mut u32) -> Status {
    unsafe { *count = 0 };
    OK
}

unsafe extern "C" fn param_get_key_time(_: *mut c_void, _: u32, _: *mut f64) -> Status {
    ERR_BAD_INDEX
}

unsafe extern "C" fn param_get_key_index(_: *mut c_void, _: f64, _: i32, _: *mut i32) -> Status {
    FAILED
}

unsafe extern "C" fn param_delete_key(_: *mut c_void, _: f64) -> Status {
    OK
}

unsafe extern "C" fn param_delete_all_keys(_: *mut c_void) -> Status {
    OK
}

unsafe extern "C" fn param_copy(_: *mut c_void, _: *mut c_void, _: f64, _: *const c_void) -> Status {
    OK
}

unsafe extern "C" fn param_edit(_: *mut c_void, _: *const c_char) -> Status {
    OK
}

unsafe extern "C" fn param_edit_end(_: *mut c_void) -> Status {
    OK
}

#[repr(C)]
pub struct ParameterSuite {
    pub param_define: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut *mut c_void) -> Status,
    pub param_get_handle: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void, *mut *mut c_void) -> Status,
    pub param_set_get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    pub param_get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> Status,
    pub param_get_value: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void, *mut c_void) -> Status,
    pub param_get_value_at_time: unsafe extern "C" fn(*mut c_void, f64, *mut c_void, *mut c_void, *mut c_void, *mut c_void) -> Status,
    pub param_get_derivative: unsafe extern "C" fn(*mut c_void, f64, *mut c_void, *mut c_void, *mut c_void, *mut c_void) -> Status,
    pub param_get_integral: unsafe extern "C" fn(*mut c_void, f64, f64, *mut c_void, *mut c_void, *mut c_void, *mut c_void) -> Status,
    pub param_set_value: unsafe extern "C" fn(*mut c_void, u64, u64, u64, u64) -> Status,
    pub param_set_value_at_time: unsafe extern "C" fn(*mut c_void, f64, u64, u64, u64, u64) -> Status,
    pub param_get_num_keys: unsafe extern "C" fn(*mut c_void, *mut u32) -> Status,
    pub param_get_key_time: unsafe extern "C" fn(*mut c_void, u32, *mut f64) -> Status,
    pub param_get_key_index: unsafe extern "C" fn(*mut c_void, f64, i32, *mut i32) -> Status,
    pub param_delete_key: unsafe extern "C" fn(*mut c_void, f64) -> Status,
    pub param_delete_all_keys: unsafe extern "C" fn(*mut c_void) -> Status,
    pub param_copy: unsafe extern "C" fn(*mut c_void, *mut c_void, f64, *const c_void) -> Status,
    pub param_edit_begin: unsafe extern "C" fn(*mut c_void, *const c_char) -> Status,
    pub param_edit_end: unsafe extern "C" fn(*mut c_void) -> Status,
}

pub static PARAMETER_SUITE: ParameterSuite = ParameterSuite {
    param_define,
    param_get_handle,
    param_set_get_property_set,
    param_get_property_set,
    param_get_value,
    param_get_value_at_time,
    param_get_derivative,
    param_get_integral,
    param_set_value,
    param_set_value_at_time,
    param_get_num_keys,
    param_get_key_time,
    param_get_key_index,
    param_delete_key,
    param_delete_all_keys,
    param_copy,
    param_edit_begin: param_edit,
    param_edit_end,
};

unsafe extern "C" fn memory_alloc(_: *mut c_void, bytes: usize, out: *mut *mut c_void) -> Status {
    let mut block = vec![0u64; bytes.div_ceil(8) + 1].into_boxed_slice();
    block[0] = block.len() as u64;
    let start = Box::into_raw(block) as *mut u64;
    unsafe { *out = start.add(1).cast() };
    OK
}

unsafe extern "C" fn memory_free(memory: *mut c_void) -> Status {
    if memory.is_null() {
        return OK;
    }
    unsafe {
        let start = (memory as *mut u64).sub(1);
        let len = *start as usize;
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(start, len)));
    }
    OK
}

#[repr(C)]
pub struct MemorySuite {
    pub memory_alloc: unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> Status,
    pub memory_free: unsafe extern "C" fn(*mut c_void) -> Status,
}

pub static MEMORY_SUITE: MemorySuite = MemorySuite { memory_alloc, memory_free };

unsafe extern "C" fn multi_thread(work: unsafe extern "C" fn(u32, u32, *mut c_void), threads: u32, arg: *mut c_void) -> Status {
    for i in 0..threads.max(1) {
        unsafe { work(i, threads.max(1), arg) };
    }
    OK
}

unsafe extern "C" fn cpus(count: *mut u32) -> Status {
    unsafe { *count = 1 };
    OK
}

unsafe extern "C" fn thread_index(index: *mut u32) -> Status {
    unsafe { *index = 0 };
    OK
}

unsafe extern "C" fn spawned() -> i32 {
    0
}

unsafe extern "C" fn mutex_create(out: *mut *mut c_void, _: i32) -> Status {
    unsafe { *out = Box::into_raw(Box::new(0u8)).cast() };
    OK
}

unsafe extern "C" fn mutex_destroy(mutex: *mut c_void) -> Status {
    if !mutex.is_null() {
        drop(unsafe { Box::from_raw(mutex as *mut u8) });
    }
    OK
}

unsafe extern "C" fn mutex_noop(_: *mut c_void) -> Status {
    OK
}

#[repr(C)]
pub struct MultiThreadSuite {
    pub multi_thread: unsafe extern "C" fn(unsafe extern "C" fn(u32, u32, *mut c_void), u32, *mut c_void) -> Status,
    pub multi_thread_num_cpus: unsafe extern "C" fn(*mut u32) -> Status,
    pub multi_thread_index: unsafe extern "C" fn(*mut u32) -> Status,
    pub multi_thread_is_spawned_thread: unsafe extern "C" fn() -> i32,
    pub mutex_create: unsafe extern "C" fn(*mut *mut c_void, i32) -> Status,
    pub mutex_destroy: unsafe extern "C" fn(*mut c_void) -> Status,
    pub mutex_lock: unsafe extern "C" fn(*mut c_void) -> Status,
    pub mutex_unlock: unsafe extern "C" fn(*mut c_void) -> Status,
    pub mutex_try_lock: unsafe extern "C" fn(*mut c_void) -> Status,
}

pub static MULTI_THREAD_SUITE: MultiThreadSuite = MultiThreadSuite {
    multi_thread,
    multi_thread_num_cpus: cpus,
    multi_thread_index: thread_index,
    multi_thread_is_spawned_thread: spawned,
    mutex_create,
    mutex_destroy,
    mutex_lock: mutex_noop,
    mutex_unlock: mutex_noop,
    mutex_try_lock: mutex_noop,
};

unsafe extern "C" fn message(_: *mut c_void, kind: *const c_char, _: *const c_char, _: *const c_char) -> Status {
    if key(kind) == "OfxMessageQuestion" { REPLY_DEFAULT } else { OK }
}

#[repr(C)]
pub struct MessageSuite {
    pub message: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char) -> Status,
}

pub static MESSAGE_SUITE: MessageSuite = MessageSuite { message };

#[repr(C)]
pub struct Host {
    pub host: *mut c_void,
    pub fetch_suite: unsafe extern "C" fn(host: *mut c_void, name: *const c_char, version: i32) -> *const c_void,
}

unsafe extern "C" fn fetch_suite(_: *mut c_void, name: *const c_char, version: i32) -> *const c_void {
    match (key(name).as_str(), version) {
        ("OfxPropertySuite", 1) => (&PROPERTY_SUITE as *const PropertySuite).cast(),
        ("OfxImageEffectSuite", 1) => (&IMAGE_EFFECT_SUITE as *const ImageEffectSuite).cast(),
        ("OfxParameterSuite", 1) => (&PARAMETER_SUITE as *const ParameterSuite).cast(),
        ("OfxMemorySuite", 1) => (&MEMORY_SUITE as *const MemorySuite).cast(),
        ("OfxMultiThreadSuite", 1) => (&MULTI_THREAD_SUITE as *const MultiThreadSuite).cast(),
        ("OfxMessageSuite", 1) => (&MESSAGE_SUITE as *const MessageSuite).cast(),
        _ => std::ptr::null(),
    }
}

fn host() -> *mut Host {
    static HOST: OnceLock<usize> = OnceLock::new();
    let made = *HOST.get_or_init(|| {
        let mut p = Props::default();
        p.strs("OfxPropName", &["com.kaleido.suite"])
            .strs("OfxPropLabel", &["Kaleido Suite"])
            .ints("OfxPropAPIVersion", &[1, 4])
            .ints("OfxImageEffectHostPropIsBackground", &[0])
            .ints("OfxImageEffectPropSupportsOverlays", &[0])
            .ints("OfxImageEffectPropSupportsMultiResolution", &[0])
            .ints("OfxImageEffectPropSupportsTiles", &[0])
            .ints("OfxImageEffectPropTemporalClipAccess", &[0])
            .strs("OfxImageEffectPropSupportedComponents", &["OfxImageComponentRGBA"])
            .strs("OfxImageEffectPropSupportedContexts", &[FILTER_CONTEXT, GENERAL_CONTEXT])
            .strs("OfxImageEffectPropSupportedPixelDepths", &["OfxBitDepthByte", "OfxBitDepthFloat"])
            .ints("OfxImageEffectPropSupportsMultipleClipDepths", &[0])
            .ints("OfxImageEffectPropSupportsMultipleClipPARs", &[0])
            .ints("OfxImageEffectPropSetableFrameRate", &[0])
            .ints("OfxImageEffectPropSetableFielding", &[0])
            .ints("OfxParamHostPropSupportsCustomInteract", &[0])
            .ints("OfxParamHostPropSupportsStringAnimation", &[0])
            .ints("OfxParamHostPropSupportsChoiceAnimation", &[0])
            .ints("OfxParamHostPropSupportsBooleanAnimation", &[0])
            .ints("OfxParamHostPropSupportsCustomAnimation", &[0])
            .ints("OfxParamHostPropMaxParameters", &[-1])
            .ints("OfxParamHostPropMaxPages", &[0])
            .ints("OfxParamHostPropPageRowColumnCount", &[0, 0]);
        let props = Box::into_raw(Box::new(p));
        Box::into_raw(Box::new(Host { host: props.cast(), fetch_suite })) as usize
    });
    made as *mut Host
}

/// One plugin of an OpenFX binary, as it exports it.
#[repr(C)]
pub struct OfxPlugin {
    pub plugin_api: *const c_char,
    pub api_version: i32,
    pub plugin_identifier: *const c_char,
    pub version_major: u32,
    pub version_minor: u32,
    pub set_host: unsafe extern "C" fn(host: *mut Host),
    pub main_entry: unsafe extern "C" fn(action: *const c_char, handle: *const c_void, in_args: *mut c_void, out_args: *mut c_void) -> Status,
}

struct Module {
    library: Option<HMODULE>,
    plugins: Vec<*const OfxPlugin>,
    loaded: Vec<bool>,
    users: usize,
}

unsafe impl Send for Module {}

static MODULES: Mutex<Option<HashMap<PathBuf, Module>>> = Mutex::new(None);

/// The file Windows loads for an `.ofx.bundle` (or an `.ofx` itself).
pub fn binary_of(path: &Path) -> PathBuf {
    if path.is_dir() {
        let name = path.file_name().map(|n| n.to_string_lossy().trim_end_matches(".bundle").to_owned()).unwrap_or_default();
        return path.join("Contents").join("Win64").join(name);
    }
    path.to_path_buf()
}

fn plugins_of(path: &Path) -> Result<Vec<*const OfxPlugin>, String> {
    let mut all = MODULES.lock().map_err(|_| "The effect list is broken".to_owned())?;
    let all = all.get_or_insert_with(HashMap::new);
    if let Some(module) = all.get_mut(path) {
        module.users += 1;
        return Ok(module.plugins.clone());
    }
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    unsafe {
        let library = LoadLibraryW(&HSTRING::from(binary_of(path).as_os_str())).map_err(|e| format!("Could not load {name}: {}", e.message()))?;
        let (Some(count), Some(get)) = (GetProcAddress(library, s!("OfxGetNumberOfPlugins")), GetProcAddress(library, s!("OfxGetPlugin"))) else {
            let _ = FreeLibrary(library);
            return Err(format!("{name} is not an OpenFX plugin"));
        };
        if let Some(set_host) = GetProcAddress(library, s!("OfxSetHost")) {
            let set_host: unsafe extern "C" fn(*const Host) -> Status = std::mem::transmute(set_host);
            set_host(host());
        }
        let count: unsafe extern "C" fn() -> i32 = std::mem::transmute(count);
        let get: unsafe extern "C" fn(i32) -> *const OfxPlugin = std::mem::transmute(get);
        let plugins: Vec<*const OfxPlugin> = (0..count()).map(|i| get(i)).filter(|p| !p.is_null()).collect();
        let n = plugins.len();
        all.insert(path.to_path_buf(), Module { library: Some(library), plugins: plugins.clone(), loaded: vec![false; n], users: 1 });
        Ok(plugins)
    }
}

fn mark_loaded(path: &Path, index: usize) -> bool {
    let Ok(mut all) = MODULES.lock() else { return false };
    let Some(module) = all.as_mut().and_then(|a| a.get_mut(path)) else { return false };
    let before = module.loaded.get(index).copied().unwrap_or(true);
    if let Some(flag) = module.loaded.get_mut(index) {
        *flag = true;
    }
    !before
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
            for (plugin, loaded) in module.plugins.iter().zip(&module.loaded) {
                if *loaded {
                    ((**plugin).main_entry)(c"OfxActionUnload".as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut());
                }
            }
            if let Some(library) = module.library {
                let _ = FreeLibrary(library);
            }
        }
    }
}

/// Registers plugins that are already in the process (one built into a test) under
/// `path`, as if its binary had been loaded.
pub fn register(path: &Path, plugins: Vec<*const OfxPlugin>) {
    if let Ok(mut all) = MODULES.lock() {
        let n = plugins.len();
        all.get_or_insert_with(HashMap::new).entry(path.to_path_buf()).or_insert(Module { library: None, plugins, loaded: vec![false; n], users: 1 });
    }
}

fn text(p: *const c_char) -> String {
    key(p)
}

fn is_image_effect(plugin: &OfxPlugin) -> bool {
    text(plugin.plugin_api) == "OfxImageEffectPluginAPI"
}

/// The image effects in the OpenFX binary or bundle at `path`, by identifier.
pub fn identifiers(path: &Path) -> Result<Vec<String>, String> {
    let plugins = plugins_of(path)?;
    let found = plugins.iter().map(|p| unsafe { &**p }).filter(|p| is_image_effect(p)).map(|p| text(p.plugin_identifier)).collect();
    let_go(path);
    Ok(found)
}

fn failed(status: Status) -> bool {
    status != OK && status != REPLY_DEFAULT
}

unsafe fn entry(plugin: *const OfxPlugin, action: &CStr, handle: *mut Effect, in_args: Option<&mut Props>) -> Status {
    let args = in_args.map_or(std::ptr::null_mut(), |a| (a as *mut Props).cast());
    unsafe { ((*plugin).main_entry)(action.as_ptr(), handle.cast_const().cast(), args, std::ptr::null_mut()) }
}

/// An OpenFX image effect made from a file, in the filter context, run on pictures of
/// any size.
pub struct Ofx {
    path: PathBuf,
    plugin: *const OfxPlugin,
    descriptor: Box<Effect>,
    instance: Option<Box<Effect>>,
    float: bool,
    values: HashMap<u32, f64>,
}

impl Ofx {
    /// The effect `id` (its identifier; empty for the first) of the OpenFX file at
    /// `path`, and its label.
    pub fn open(path: &Path, id: &str) -> Result<(Ofx, String), String> {
        let plugins = plugins_of(path)?;
        let made = Self::make(path, &plugins, id);
        if made.is_err() {
            let_go(path);
        }
        made
    }

    fn make(path: &Path, plugins: &[*const OfxPlugin], id: &str) -> Result<(Ofx, String), String> {
        let (index, plugin) = plugins
            .iter()
            .enumerate()
            .find(|(_, p)| unsafe { is_image_effect(&***p) && (id.is_empty() || text((***p).plugin_identifier) == id) })
            .map(|(i, p)| (i, *p))
            .ok_or_else(|| format!("The file has no image effect {id}"))?;
        unsafe {
            ((*plugin).set_host)(host());
            if mark_loaded(path, index) && failed(entry(plugin, c"OfxActionLoad", std::ptr::null_mut(), None)) {
                return Err("The effect would not load".to_owned());
            }
            let mut descriptor = Box::new(Effect::default());
            descriptor.props.strs("OfxPropType", &["OfxTypeImageEffect"]);
            let d: *mut Effect = &mut *descriptor;
            if failed(entry(plugin, c"OfxActionDescribe", d, None)) {
                return Err("The effect would not describe itself".to_owned());
            }
            let contexts = descriptor.props.text("OfxImageEffectPropSupportedContexts");
            let context = [FILTER_CONTEXT, GENERAL_CONTEXT].into_iter().find(|c| contexts.iter().any(|x| x == c)).ok_or("The effect cannot work as a filter")?;
            let mut args = Props::default();
            args.strs("OfxImageEffectPropContext", &[context]);
            if failed(entry(plugin, c"OfxImageEffectActionDescribeInContext", d, Some(&mut args))) {
                return Err("The effect would not describe itself as a filter".to_owned());
            }
            let depths = descriptor.props.text("OfxImageEffectPropSupportedPixelDepths");
            let float = !depths.is_empty() && !depths.iter().any(|x| x == "OfxBitDepthByte");
            let label = descriptor.props.text("OfxPropLabel").into_iter().next().filter(|l| !l.is_empty()).unwrap_or_else(|| text((*plugin).plugin_identifier));
            descriptor.props.strs("OfxImageEffectPropContext", &[context]);
            Ok((Ofx { path: path.to_path_buf(), plugin, descriptor, instance: None, float, values: HashMap::new() }, label))
        }
    }

    fn instance_for(&mut self, width: usize, height: usize) -> Option<&mut Effect> {
        let fits = self.instance.as_ref().is_some_and(|i| i.props.numbers("OfxImageEffectPropProjectSize") == [width as f64, height as f64]);
        if !fits {
            self.destroy();
            let depth = if self.float { "OfxBitDepthFloat" } else { "OfxBitDepthByte" };
            let mut made = Box::new(Effect { props: Box::new((*self.descriptor.props).clone()), ..Effect::default() });
            made.props
                .strs("OfxPropType", &["OfxTypeImageEffectInstance"])
                .ints("OfxPropIsInteractive", &[0])
                .dbls("OfxImageEffectPropProjectSize", &[width as f64, height as f64])
                .dbls("OfxImageEffectPropProjectExtent", &[width as f64, height as f64])
                .dbls("OfxImageEffectPropProjectOffset", &[0.0, 0.0])
                .dbls("OfxImageEffectPropProjectPixelAspectRatio", &[1.0])
                .dbls("OfxImageEffectInstancePropEffectDuration", &[1e6])
                .dbls("OfxImageEffectPropFrameRate", &[FRAME_RATE])
                .ptr("OfxPropInstanceData", std::ptr::null_mut());
            let owner: *mut Effect = &mut *made;
            for clip in &self.descriptor.clips {
                let mut props = (*clip.props).clone();
                props
                    .strs("OfxImageEffectPropPixelDepth", &[depth])
                    .strs("OfxImageClipPropUnmappedPixelDepth", &[depth])
                    .strs("OfxImageEffectPropComponents", &["OfxImageComponentRGBA"])
                    .strs("OfxImageClipPropUnmappedComponents", &["OfxImageComponentRGBA"])
                    .strs("OfxImageEffectPropPreMultiplication", &["OfxImageUnPreMultiplied"])
                    .dbls("OfxImagePropPixelAspectRatio", &[1.0])
                    .dbls("OfxImageEffectPropFrameRate", &[FRAME_RATE])
                    .dbls("OfxImageEffectPropUnmappedFrameRate", &[FRAME_RATE])
                    .dbls("OfxImageEffectPropFrameRange", &[0.0, 1e6])
                    .dbls("OfxImageEffectPropUnmappedFrameRange", &[0.0, 1e6])
                    .strs("OfxImageClipPropFieldOrder", &["OfxImageFieldNone"])
                    .ints("OfxImageClipPropConnected", &[1])
                    .ints("OfxImageClipPropContinuousSamples", &[0]);
                made.clips.push(Box::new(Clip { name: clip.name.clone(), props: Box::new(props), owner }));
            }
            for p in &self.descriptor.params.params {
                let mut copy = OfxParam { kind: p.kind.clone(), name: p.name.clone(), props: Box::new((*p.props).clone()), values: Vec::new(), text: CString::default() };
                let defaults = copy.props.numbers("OfxParamPropDefault");
                copy.values = (0..copy.dimensions()).map(|i| defaults.get(i).copied().unwrap_or(0.0)).collect();
                if copy.kind == "OfxParamTypeString" {
                    copy.text = CString::new(copy.props.text("OfxParamPropDefault").into_iter().next().unwrap_or_default()).unwrap_or_default();
                }
                made.params.params.push(Box::new(copy));
            }
            let instance: *mut Effect = &mut *made;
            if failed(unsafe { entry(self.plugin, c"OfxActionCreateInstance", instance, None) }) {
                return None;
            }
            self.instance = Some(made);
            let values: Vec<(u32, f64)> = self.values.iter().map(|(k, v)| (*k, *v)).collect();
            for (id, value) in values {
                self.write(id, value);
            }
        }
        self.instance.as_deref_mut()
    }

    fn write(&mut self, id: u32, value: f64) {
        let (index, part) = ((id / 4) as usize, (id % 4) as usize);
        if let Some(p) = self.instance.as_mut().and_then(|i| i.params.params.get_mut(index))
            && let Some(slot) = p.values.get_mut(part)
        {
            *slot = value;
        }
    }

    fn destroy(&mut self) {
        if let Some(mut instance) = self.instance.take() {
            let handle: *mut Effect = &mut *instance;
            unsafe { entry(self.plugin, c"OfxActionDestroyInstance", handle, None) };
        }
    }
}

impl Filter for Ofx {
    fn params(&mut self) -> Vec<Param> {
        if self.instance.is_none() && self.instance_for(8, 8).is_none() {
            return Vec::new();
        }
        let Some(instance) = &self.instance else { return Vec::new() };
        let mut found = Vec::new();
        for (index, p) in instance.params.params.iter().enumerate().filter(|(_, p)| p.shown()) {
            let label = p.props.text("OfxPropLabel").into_iter().next().filter(|l| !l.is_empty()).unwrap_or_else(|| p.name.clone());
            let (min, max) = p.range();
            let parts = ["", " (2)", " (3)", " (4)"];
            let names: Vec<String> = match p.kind.as_str() {
                "OfxParamTypeRGB" | "OfxParamTypeRGBA" => ["red", "green", "blue", "alpha"].iter().map(|c| format!("{label} ({c})")).collect(),
                _ if p.dimensions() > 1 => parts.iter().map(|s| format!("{label}{s}")).collect(),
                _ => vec![label.clone()],
            };
            for (part, value) in p.values.iter().enumerate() {
                let (lo, hi) = if p.kind.starts_with("OfxParamTypeRGB") { (0.0, 1.0) } else { (min, max) };
                found.push(Param { id: (index * 4 + part) as u32, name: names.get(part).cloned().unwrap_or_else(|| label.clone()), min: lo, max: hi, value: *value });
            }
        }
        found
    }

    fn set(&mut self, id: u32, value: f64) {
        self.values.insert(id, value);
        self.write(id, value);
    }

    fn apply(&mut self, time: f64, rgba: &mut [u8], width: usize, height: usize) {
        if rgba.len() < width * height * 4 || width == 0 || height == 0 {
            return;
        }
        let float = self.float;
        let plugin = self.plugin;
        let Some(instance) = self.instance_for(width, height) else { return };
        let row = width * 4;
        let flipped: Vec<u8> = (0..height).rev().flat_map(|y| rgba[y * row..(y + 1) * row].iter().copied()).collect();
        let source = if float { flipped.iter().flat_map(|v| (f32::from(*v) / 255.0).to_ne_bytes()).collect() } else { flipped };
        let output = vec![0u8; source.len()];
        instance.frame = Some(Frame { width, height, float, source, output });
        let handle: *mut Effect = instance;
        LIVE.with(|live| live.set(handle as usize));
        let frame_time = time * FRAME_RATE;
        let window = [0, 0, width as i32, height as i32];
        let mut sequence = Props::default();
        sequence.dbls("OfxImageEffectPropFrameRange", &[frame_time, frame_time]).dbls("OfxImageEffectPropFrameStep", &[1.0]).ints("OfxPropIsInteractive", &[0]).dbls("OfxImageEffectPropRenderScale", &[1.0, 1.0]).ints("OfxImageEffectPropSequentialRenderStatus", &[0]).ints("OfxImageEffectPropInteractiveRenderStatus", &[0]);
        let mut render = Props::default();
        render
            .dbls("OfxPropTime", &[frame_time])
            .strs("OfxImageEffectPropFieldToRender", &["OfxImageFieldNone"])
            .ints("OfxImageEffectPropRenderWindow", &window)
            .dbls("OfxImageEffectPropRenderScale", &[1.0, 1.0])
            .ints("OfxImageEffectPropSequentialRenderStatus", &[0])
            .ints("OfxImageEffectPropInteractiveRenderStatus", &[0])
            .ints("OfxImageEffectPropRenderQualityDraft", &[0]);
        let rendered = unsafe {
            entry(plugin, c"OfxImageEffectActionBeginSequenceRender", handle, Some(&mut sequence));
            let status = entry(plugin, c"OfxImageEffectActionRender", handle, Some(&mut render));
            entry(plugin, c"OfxImageEffectActionEndSequenceRender", handle, Some(&mut sequence));
            status
        };
        LIVE.with(|live| live.set(0));
        let Some(frame) = instance.frame.take() else { return };
        instance.images.clear();
        if rendered != OK {
            return;
        }
        let bytes: Vec<u8> = if float { frame.output.chunks_exact(4).map(|c| (f32::from_ne_bytes([c[0], c[1], c[2], c[3]]).clamp(0.0, 1.0) * 255.0).round() as u8).collect() } else { frame.output };
        for y in 0..height {
            rgba[y * row..(y + 1) * row].copy_from_slice(&bytes[(height - 1 - y) * row..(height - y) * row]);
        }
    }
}

impl Drop for Ofx {
    fn drop(&mut self) {
        self.destroy();
        let_go(&self.path);
    }
}

#[cfg(test)]
pub mod invert {
    //! An OpenFX image effect built into the tests, written as a plugin would be: it
    //! fetches the suites from the host, describes itself and one parameter, and turns
    //! its source to its opposite by that much, in float pictures only.
    use super::*;

    static SUITES: OnceLock<(usize, usize, usize)> = OnceLock::new();

    fn suites() -> (&'static PropertySuite, &'static ImageEffectSuite, &'static ParameterSuite) {
        let (p, e, m) = *SUITES.get().expect("the host was set");
        unsafe { (&*(p as *const PropertySuite), &*(e as *const ImageEffectSuite), &*(m as *const ParameterSuite)) }
    }

    unsafe extern "C" fn set_host(host: *mut Host) {
        unsafe {
            let fetch = (*host).fetch_suite;
            let get = |name: &CStr| fetch((*host).host, name.as_ptr(), 1) as usize;
            let _ = SUITES.set((get(c"OfxPropertySuite"), get(c"OfxImageEffectSuite"), get(c"OfxParameterSuite")));
        }
    }

    unsafe extern "C" fn main_entry(action: *const c_char, handle: *const c_void, _in: *mut c_void, _out: *mut c_void) -> Status {
        let (props, effects, params) = suites();
        let handle = handle.cast_mut();
        unsafe {
            match CStr::from_ptr(action).to_bytes() {
                b"OfxActionLoad" | b"OfxActionUnload" | b"OfxActionCreateInstance" | b"OfxActionDestroyInstance" => OK,
                b"OfxActionDescribe" => {
                    let mut set = std::ptr::null_mut();
                    (effects.get_property_set)(handle, &mut set);
                    (props.set_string)(set, c"OfxPropLabel".as_ptr(), 0, c"Test Invert".as_ptr());
                    (props.set_string)(set, c"OfxImageEffectPropSupportedContexts".as_ptr(), 0, c"OfxImageEffectContextFilter".as_ptr());
                    (props.set_string)(set, c"OfxImageEffectPropSupportedPixelDepths".as_ptr(), 0, c"OfxBitDepthFloat".as_ptr());
                    OK
                }
                b"OfxImageEffectActionDescribeInContext" => {
                    let mut clip_props = std::ptr::null_mut();
                    (effects.clip_define)(handle, c"Source".as_ptr(), &mut clip_props);
                    (effects.clip_define)(handle, c"Output".as_ptr(), &mut clip_props);
                    let mut set = std::ptr::null_mut();
                    (effects.get_param_set)(handle, &mut set);
                    let mut param_props = std::ptr::null_mut();
                    (params.param_define)(set, c"OfxParamTypeDouble".as_ptr(), c"amount".as_ptr(), &mut param_props);
                    (props.set_string)(param_props, c"OfxPropLabel".as_ptr(), 0, c"Amount".as_ptr());
                    (props.set_double)(param_props, c"OfxParamPropDefault".as_ptr(), 0, 1.0);
                    (props.set_double)(param_props, c"OfxParamPropDisplayMin".as_ptr(), 0, 0.0);
                    (props.set_double)(param_props, c"OfxParamPropDisplayMax".as_ptr(), 0, 1.0);
                    OK
                }
                b"OfxImageEffectActionRender" => {
                    let mut set = std::ptr::null_mut();
                    (effects.get_param_set)(handle, &mut set);
                    let (mut amount_param, mut amount) = (std::ptr::null_mut(), 0.0f64);
                    (params.param_get_handle)(set, c"amount".as_ptr(), &mut amount_param, std::ptr::null_mut());
                    (params.param_get_value_at_time)(amount_param, 0.0, (&mut amount as *mut f64).cast(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
                    let image = |name: &CStr| {
                        let (mut clip, mut image) = (std::ptr::null_mut(), std::ptr::null_mut());
                        (effects.clip_get_handle)(handle, name.as_ptr(), &mut clip, std::ptr::null_mut());
                        (effects.clip_get_image)(clip, 0.0, std::ptr::null(), &mut image);
                        let (mut data, mut bounds, mut row) = (std::ptr::null_mut(), [0i32; 4], 0i32);
                        (props.get_pointer)(image, c"OfxImagePropData".as_ptr(), 0, &mut data);
                        (props.get_int_n)(image, c"OfxImagePropBounds".as_ptr(), 4, bounds.as_mut_ptr());
                        (props.get_int)(image, c"OfxImagePropRowBytes".as_ptr(), 0, &mut row);
                        (image, data as *mut f32, bounds, row)
                    };
                    let (source, from, bounds, row) = image(c"Source");
                    let (output, to, _, _) = image(c"Output");
                    for y in 0..(bounds[3] - bounds[1]) as usize {
                        for x in 0..(bounds[2] - bounds[0]) as usize {
                            for k in 0..4 {
                                let at = y * row as usize / 4 + x * 4 + k;
                                let v = *from.add(at);
                                *to.add(at) = if k == 3 { v } else { v + (1.0 - 2.0 * v) * amount as f32 };
                            }
                        }
                    }
                    (effects.clip_release_image)(source);
                    (effects.clip_release_image)(output);
                    OK
                }
                _ => 3,
            }
        }
    }

    struct SyncPlugin(OfxPlugin);
    unsafe impl Sync for SyncPlugin {}
    static PLUGIN: SyncPlugin = SyncPlugin(OfxPlugin {
        plugin_api: c"OfxImageEffectPluginAPI".as_ptr(),
        api_version: 1,
        plugin_identifier: c"com.kaleido.test.invert".as_ptr(),
        version_major: 1,
        version_minor: 0,
        set_host,
        main_entry,
    });

    /// Makes the test effect loadable as if it were the OpenFX bundle at `path`.
    pub fn install(path: &Path) {
        register(path, vec![&PLUGIN.0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_openfx_effect_describes_itself_and_renders_a_filtered_picture() {
        let file = Path::new("built-in/invert.ofx.bundle");
        invert::install(file);
        assert_eq!(identifiers(file).unwrap(), ["com.kaleido.test.invert"]);
        let (mut effect, label) = Ofx::open(file, "").unwrap();
        assert_eq!(label, "Test Invert");
        assert!(effect.float, "it asked for float pictures only");
        assert_eq!(effect.params(), [Param { id: 0, name: "Amount".to_owned(), min: 0.0, max: 1.0, value: 1.0 }]);
        let mut picture = vec![255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128];
        effect.apply(0.0, &mut picture, 2, 2);
        assert_eq!(picture, [0, 255, 255, 255, 255, 0, 255, 255, 255, 255, 0, 255, 0, 0, 0, 128], "turned to its opposite, rows kept in place");
        effect.set(0, 0.5);
        let mut grey = vec![200u8, 200, 200, 255];
        effect.apply(1.0, &mut grey, 1, 1);
        assert_eq!(&grey[..3], [128, 128, 128]);
        assert!(Ofx::open(file, "no.such.effect").is_err());
        assert_eq!(binary_of(Path::new("x/Glow.ofx")), PathBuf::from("x/Glow.ofx"));
    }
}
