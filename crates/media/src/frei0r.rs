//! Video filters from frei0r plugins, run on a clip's pictures before they are drawn.
//!
//! The functions and structures below follow frei0r.h, version 1.2
//! (<https://frei0r.dyne.org>), which plugins are built against.
use crate::plugins::Param;
use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_void},
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{HSTRING, PCSTR},
};

#[repr(C)]
pub struct PluginInfo {
    pub name: *const c_char,
    pub author: *const c_char,
    pub plugin_type: i32,
    pub color_model: i32,
    pub frei0r_version: i32,
    pub major_version: i32,
    pub minor_version: i32,
    pub num_params: i32,
    pub explanation: *const c_char,
}

#[repr(C)]
pub struct ParamInfo {
    pub name: *const c_char,
    pub kind: i32,
    pub explanation: *const c_char,
}

pub const FILTER: i32 = 0;
pub const BGRA8888: i32 = 0;
pub const PARAM_BOOL: i32 = 0;
pub const PARAM_DOUBLE: i32 = 1;
pub const PARAM_COLOR: i32 = 2;
pub const PARAM_POSITION: i32 = 3;

pub type Instance = *mut c_void;

/// The functions of a frei0r plugin.
#[derive(Clone, Copy)]
pub struct Functions {
    pub init: unsafe extern "C" fn() -> i32,
    pub deinit: unsafe extern "C" fn(),
    pub get_plugin_info: unsafe extern "C" fn(info: *mut PluginInfo),
    pub get_param_info: unsafe extern "C" fn(info: *mut ParamInfo, index: i32),
    pub construct: unsafe extern "C" fn(width: u32, height: u32) -> Instance,
    pub destruct: unsafe extern "C" fn(instance: Instance),
    pub set_param_value: unsafe extern "C" fn(instance: Instance, param: *mut c_void, index: i32),
    pub get_param_value: unsafe extern "C" fn(instance: Instance, param: *mut c_void, index: i32),
    pub update: unsafe extern "C" fn(instance: Instance, time: f64, input: *const u32, output: *mut u32),
}

struct Module {
    library: Option<HMODULE>,
    functions: Functions,
    users: usize,
}

unsafe impl Send for Module {}

static MODULES: Mutex<Option<HashMap<PathBuf, Module>>> = Mutex::new(None);

unsafe fn function<T>(library: HMODULE, name: &CStr) -> Option<T> {
    let found = unsafe { GetProcAddress(library, PCSTR(name.as_ptr().cast())) }?;
    Some(unsafe { std::mem::transmute_copy(&found) })
}

fn functions_of(path: &Path) -> Result<Functions, String> {
    let mut all = MODULES.lock().map_err(|_| "The filter list is broken".to_owned())?;
    let all = all.get_or_insert_with(HashMap::new);
    if let Some(module) = all.get_mut(path) {
        module.users += 1;
        return Ok(module.functions);
    }
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    unsafe {
        let library = LoadLibraryW(&HSTRING::from(path.as_os_str())).map_err(|e| format!("Could not load {name}: {}", e.message()))?;
        let found = (|| {
            Some(Functions {
                init: function(library, c"f0r_init")?,
                deinit: function(library, c"f0r_deinit")?,
                get_plugin_info: function(library, c"f0r_get_plugin_info")?,
                get_param_info: function(library, c"f0r_get_param_info")?,
                construct: function(library, c"f0r_construct")?,
                destruct: function(library, c"f0r_destruct")?,
                set_param_value: function(library, c"f0r_set_param_value")?,
                get_param_value: function(library, c"f0r_get_param_value")?,
                update: function(library, c"f0r_update")?,
            })
        })();
        let Some(functions) = found else {
            let _ = FreeLibrary(library);
            return Err(format!("{name} is not a frei0r filter"));
        };
        if (functions.init)() == 0 {
            let _ = FreeLibrary(library);
            return Err(format!("{name} would not start"));
        }
        all.insert(path.to_path_buf(), Module { library: Some(library), functions, users: 1 });
        Ok(functions)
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
            (module.functions.deinit)();
            if let Some(library) = module.library {
                let _ = FreeLibrary(library);
            }
        }
    }
}

/// Registers functions that are already in the process (a filter built into a test)
/// under `path`, as if its file had been loaded.
pub fn register(path: &Path, functions: Functions) {
    if let Ok(mut all) = MODULES.lock() {
        all.get_or_insert_with(HashMap::new).entry(path.to_path_buf()).or_insert(Module { library: None, functions, users: 1 });
    }
}

fn text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

/// What a frei0r filter's parameter `index` offers as sliders: a bool or a number
/// is one, a colour three (red, green, blue), a position two (across, down). Each gets
/// the id `index * 4 + part`.
fn sliders(kind: i32, index: i32, name: &str) -> Vec<(u32, String)> {
    let id = |part: u32| index as u32 * 4 + part;
    match kind {
        PARAM_BOOL | PARAM_DOUBLE => vec![(id(0), name.to_owned())],
        PARAM_COLOR => ["red", "green", "blue"].iter().enumerate().map(|(i, c)| (id(i as u32), format!("{name} ({c})"))).collect(),
        PARAM_POSITION => ["across", "down"].iter().enumerate().map(|(i, c)| (id(i as u32), format!("{name} ({c})"))).collect(),
        _ => Vec::new(),
    }
}

/// A frei0r filter made from a file, run on pictures of any size.
pub struct Frei0r {
    path: PathBuf,
    functions: Functions,
    instance: Instance,
    size: (usize, usize),
    bgra: bool,
    kinds: Vec<i32>,
    values: HashMap<u32, f64>,
}

impl Frei0r {
    /// The filter in the file at `path`, and its name.
    pub fn open(path: &Path) -> Result<(Frei0r, String), String> {
        let functions = functions_of(path)?;
        let mut info: PluginInfo = unsafe { std::mem::zeroed() };
        unsafe { (functions.get_plugin_info)(&mut info) };
        if info.plugin_type != FILTER {
            let_go(path);
            return Err(format!("{} makes pictures rather than changing them", text(info.name)));
        }
        let kinds = (0..info.num_params)
            .map(|i| {
                let mut p: ParamInfo = unsafe { std::mem::zeroed() };
                unsafe { (functions.get_param_info)(&mut p, i) };
                p.kind
            })
            .collect();
        let filter = Frei0r { path: path.to_path_buf(), functions, instance: std::ptr::null_mut(), size: (0, 0), bgra: info.color_model == BGRA8888, kinds, values: HashMap::new() };
        Ok((filter, text(info.name)))
    }

    fn ready(&mut self, size: (usize, usize)) -> bool {
        if self.size != size || self.instance.is_null() {
            unsafe {
                if !self.instance.is_null() {
                    (self.functions.destruct)(self.instance);
                }
                self.instance = (self.functions.construct)(size.0 as u32, size.1 as u32);
            }
            self.size = size;
            let values: Vec<(u32, f64)> = self.values.iter().map(|(k, v)| (*k, *v)).collect();
            values.into_iter().for_each(|(id, value)| self.write(id, value));
        }
        !self.instance.is_null()
    }

    fn write(&mut self, id: u32, value: f64) {
        let (index, part) = ((id / 4) as i32, (id % 4) as usize);
        let Some(&kind) = self.kinds.get(index as usize) else { return };
        if self.instance.is_null() {
            return;
        }
        unsafe {
            match kind {
                PARAM_BOOL | PARAM_DOUBLE => {
                    let mut v = value;
                    (self.functions.set_param_value)(self.instance, (&mut v as *mut f64).cast(), index);
                }
                PARAM_COLOR => {
                    let mut colour = [0f32; 3];
                    (self.functions.get_param_value)(self.instance, colour.as_mut_ptr().cast(), index);
                    colour[part.min(2)] = value as f32;
                    (self.functions.set_param_value)(self.instance, colour.as_mut_ptr().cast(), index);
                }
                PARAM_POSITION => {
                    let mut place = [0f64; 2];
                    (self.functions.get_param_value)(self.instance, place.as_mut_ptr().cast(), index);
                    place[part.min(1)] = value;
                    (self.functions.set_param_value)(self.instance, place.as_mut_ptr().cast(), index);
                }
                _ => {}
            }
        }
    }
}

impl crate::filters::Filter for Frei0r {
    fn params(&mut self) -> Vec<Param> {
        if self.instance.is_null() && !self.ready((8, 8)) {
            return Vec::new();
        }
        let functions = self.functions;
        let mut found = Vec::new();
        for (index, kind) in self.kinds.clone().into_iter().enumerate() {
            let mut p: ParamInfo = unsafe { std::mem::zeroed() };
            unsafe { (functions.get_param_info)(&mut p, index as i32) };
            let mut raw = [0f64; 4];
            unsafe { (functions.get_param_value)(self.instance, raw.as_mut_ptr().cast(), index as i32) };
            let values: Vec<f64> = match kind {
                PARAM_COLOR => {
                    let colour: [f32; 3] = unsafe { std::mem::transmute_copy(&raw) };
                    colour.iter().map(|v| f64::from(*v)).collect()
                }
                PARAM_POSITION => raw[..2].to_vec(),
                _ => vec![raw[0]],
            };
            for ((id, name), value) in sliders(kind, index as i32, &text(p.name)).into_iter().zip(values) {
                found.push(Param { id, name, min: 0.0, max: 1.0, value });
            }
        }
        found
    }

    fn set(&mut self, id: u32, value: f64) {
        self.values.insert(id, value);
        self.write(id, value);
    }

    fn apply(&mut self, time: f64, rgba: &mut [u8], width: usize, height: usize) {
        if rgba.len() < width * height * 4 || !self.ready((width, height)) {
            return;
        }
        let swap = |pixels: &mut [u8]| pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        let mut input: Vec<u32> = rgba.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect();
        if self.bgra {
            input.iter_mut().for_each(|p| {
                let b = p.to_le_bytes();
                *p = u32::from_le_bytes([b[2], b[1], b[0], b[3]]);
            });
        }
        let mut output = vec![0u32; input.len()];
        unsafe { (self.functions.update)(self.instance, time, input.as_ptr(), output.as_mut_ptr()) };
        for (to, from) in rgba.chunks_exact_mut(4).zip(&output) {
            to.copy_from_slice(&from.to_le_bytes());
        }
        if self.bgra {
            swap(rgba);
        }
    }
}

impl Drop for Frei0r {
    fn drop(&mut self) {
        if !self.instance.is_null() {
            unsafe { (self.functions.destruct)(self.instance) };
        }
        let_go(&self.path);
    }
}

#[cfg(test)]
pub mod invert {
    //! A frei0r filter built into the tests: one number, how far each colour is turned
    //! to its opposite; it works in BGRA, as many do.
    use super::*;

    struct Inverter {
        amount: f64,
        pixels: usize,
    }

    unsafe extern "C" fn init() -> i32 {
        1
    }
    unsafe extern "C" fn deinit() {}
    unsafe extern "C" fn plugin_info(info: *mut PluginInfo) {
        unsafe {
            (*info).name = c"Test Invert".as_ptr();
            (*info).plugin_type = FILTER;
            (*info).color_model = BGRA8888;
            (*info).num_params = 1;
        }
    }
    unsafe extern "C" fn param_info(info: *mut ParamInfo, _: i32) {
        unsafe {
            (*info).name = c"Amount".as_ptr();
            (*info).kind = PARAM_DOUBLE;
        }
    }
    unsafe extern "C" fn construct(width: u32, height: u32) -> Instance {
        Box::into_raw(Box::new(Inverter { amount: 1.0, pixels: (width * height) as usize })).cast()
    }
    unsafe extern "C" fn destruct(instance: Instance) {
        drop(unsafe { Box::from_raw(instance as *mut Inverter) });
    }
    unsafe extern "C" fn set_value(instance: Instance, param: *mut c_void, _: i32) {
        unsafe { (*(instance as *mut Inverter)).amount = *(param as *const f64) };
    }
    unsafe extern "C" fn get_value(instance: Instance, param: *mut c_void, _: i32) {
        unsafe { *(param as *mut f64) = (*(instance as *mut Inverter)).amount };
    }
    unsafe extern "C" fn update(instance: Instance, _: f64, input: *const u32, output: *mut u32) {
        unsafe {
            let inverter = &*(instance as *mut Inverter);
            let amount = inverter.amount;
            for i in 0..inverter.pixels {
                let [b, g, r, a] = (*input.add(i)).to_le_bytes();
                let turn = |v: u8| (f64::from(v) + (255.0 - 2.0 * f64::from(v)) * amount).round() as u8;
                *output.add(i) = u32::from_le_bytes([turn(b), turn(g), turn(r) / 2, a]);
            }
        }
    }

    /// Makes the test filter loadable as if it were the file at `path`.
    pub fn install(path: &Path) {
        register(path, Functions { init, deinit, get_plugin_info: plugin_info, get_param_info: param_info, construct, destruct, set_param_value: set_value, get_param_value: get_value, update });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filters::Filter;

    #[test]
    fn a_frei0r_filter_changes_the_picture_in_its_own_colour_order() {
        let file = Path::new("built-in/invert.dll");
        invert::install(file);
        let (mut filter, name) = Frei0r::open(file).unwrap();
        assert_eq!(name, "Test Invert");
        assert_eq!(filter.params(), [Param { id: 0, name: "Amount".to_owned(), min: 0.0, max: 1.0, value: 1.0 }]);
        let mut picture = vec![200u8, 100, 50, 255, 0, 0, 0, 255, 255, 255, 255, 255, 10, 20, 30, 255];
        filter.set(0, 1.0);
        filter.apply(0.0, &mut picture, 2, 2);
        assert_eq!(&picture[..4], [27, 155, 205, 255], "red is halved as the filter sees it, in BGRA, so blue here");
        assert_eq!(sliders(PARAM_COLOR, 2, "Tint").iter().map(|(id, _)| *id).collect::<Vec<_>>(), [8, 9, 10]);
    }
}
