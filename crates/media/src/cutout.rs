//! Background removal: a portrait-matting model (MODNet, Apache 2.0, downloaded on
//! first use) run through ONNX Runtime (MIT, its DLL bundled), giving each picture an
//! alpha that keeps the people in it.
//!
//! ONNX Runtime is used through its C API (onnxruntime_c_api.h, version 1.32): a table
//! of functions whose places below are those of that header.
use std::{
    ffi::{CStr, CString, c_char, c_void},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows::{
    Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    core::{HSTRING, s},
};

/// The model the app uses, and where it is published.
pub const MODEL: (&str, &str) = ("modnet.onnx", "https://huggingface.co/Xenova/modnet/resolve/main/onnx/model.onnx");

const API_VERSION: u32 = 32;
const GET_ERROR_MESSAGE: usize = 2;
const CREATE_ENV: usize = 3;
const CREATE_SESSION: usize = 7;
const RUN: usize = 9;
const CREATE_SESSION_OPTIONS: usize = 10;
const SET_INTRA_OP_THREADS: usize = 24;
const SESSION_INPUT_NAME: usize = 36;
const SESSION_OUTPUT_NAME: usize = 37;
const CREATE_TENSOR: usize = 49;
const TENSOR_DATA: usize = 51;
const DIMENSIONS_COUNT: usize = 61;
const DIMENSIONS: usize = 62;
const TENSOR_SHAPE: usize = 65;
const CPU_MEMORY_INFO: usize = 69;
const ALLOCATOR_FREE: usize = 76;
const DEFAULT_ALLOCATOR: usize = 78;
const RELEASE_STATUS: usize = 93;
const RELEASE_MEMORY_INFO: usize = 94;
const RELEASE_SESSION: usize = 95;
const RELEASE_VALUE: usize = 96;
const RELEASE_SHAPE: usize = 99;
const RELEASE_SESSION_OPTIONS: usize = 100;
const TENSOR_FLOAT: i32 = 1;
const LOG_WARNING: i32 = 2;

type Raw = *mut c_void;

#[repr(C)]
struct ApiBase {
    get_api: unsafe extern "system" fn(version: u32) -> *const *const c_void,
    get_version_string: unsafe extern "system" fn() -> *const c_char,
}

/// Where `onnxruntime.dll` is: the folder `KALEIDO_ONNXRUNTIME` names, an
/// `onnxruntime` folder beside the running program, or the build's own
/// `third_party\onnxruntime`.
pub fn runtime_dir() -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::var_os("KALEIDO_ONNXRUNTIME").map(PathBuf::from).into_iter().collect();
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        places.push(dir.join("onnxruntime"));
    }
    places.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third_party").join("onnxruntime"));
    places.into_iter().find(|dir| dir.join("onnxruntime.dll").is_file())
}

struct Api(*const *const c_void);
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let dll = runtime_dir()?.join("onnxruntime.dll");
        let library = LoadLibraryW(&HSTRING::from(dll.as_os_str())).ok()?;
        let base = GetProcAddress(library, s!("OrtGetApiBase"))?;
        let base: unsafe extern "system" fn() -> *const ApiBase = std::mem::transmute(base);
        let table = ((*base()).get_api)(API_VERSION);
        (!table.is_null()).then_some(Api(table))
    })
    .as_ref()
    .ok_or_else(|| "ONNX Runtime was not found beside Kaleido Suite".to_owned())
}

impl Api {
    unsafe fn at<T: Copy>(&self, index: usize) -> T {
        unsafe { std::mem::transmute_copy(&*self.0.add(index)) }
    }

    /// The message of a failed call's status, which it lets go of; none for success.
    fn check(&self, status: Raw) -> Result<(), String> {
        if status.is_null() {
            return Ok(());
        }
        unsafe {
            let message: unsafe extern "system" fn(Raw) -> *const c_char = self.at(GET_ERROR_MESSAGE);
            let text = CStr::from_ptr(message(status)).to_string_lossy().into_owned();
            let release: unsafe extern "system" fn(Raw) = self.at(RELEASE_STATUS);
            release(status);
            Err(text)
        }
    }

    fn release(&self, index: usize, object: Raw) {
        if !object.is_null() {
            unsafe {
                let release: unsafe extern "system" fn(Raw) = self.at(index);
                release(object);
            }
        }
    }
}

/// A loaded matting model, ready to make alphas.
pub struct Cutout {
    api: &'static Api,
    session: Raw,
    memory: Raw,
    input: CString,
    output: CString,
}

unsafe impl Send for Cutout {}

/// The size a `width` × `height` picture is given to the model at: its short side
/// 512 (or less, for a smaller picture), both sides a multiple of 32.
fn model_size(width: usize, height: usize) -> (usize, usize) {
    let scale = (512.0 / width.min(height).max(1) as f64).min(1.0);
    let side = |v: usize| (((v as f64 * scale) / 32.0).round() as usize).max(1) * 32;
    (side(width), side(height))
}

impl Cutout {
    pub fn open(model: &Path) -> Result<Cutout, String> {
        let api = api()?;
        let fail = |why: String| format!("The cut-out model could not be loaded: {why}");
        unsafe {
            static ENV: OnceLock<usize> = OnceLock::new();
            let env = *ENV.get_or_init(|| {
                let create: unsafe extern "system" fn(i32, *const c_char, *mut Raw) -> Raw = api.at(CREATE_ENV);
                let mut env: Raw = std::ptr::null_mut();
                api.check(create(LOG_WARNING, c"kaleido-suite".as_ptr(), &mut env)).map_or(0, |_| env as usize)
            });
            if env == 0 {
                return Err(fail("ONNX Runtime would not start".to_owned()));
            }
            let mut options: Raw = std::ptr::null_mut();
            let create_options: unsafe extern "system" fn(*mut Raw) -> Raw = api.at(CREATE_SESSION_OPTIONS);
            api.check(create_options(&mut options)).map_err(fail)?;
            let threads: unsafe extern "system" fn(Raw, i32) -> Raw = api.at(SET_INTRA_OP_THREADS);
            api.check(threads(options, std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32)).map_err(fail)?;
            let wide: Vec<u16> = model.as_os_str().encode_wide().chain([0]).collect();
            let mut session: Raw = std::ptr::null_mut();
            let create_session: unsafe extern "system" fn(Raw, *const u16, Raw, *mut Raw) -> Raw = api.at(CREATE_SESSION);
            let made = api.check(create_session(env as Raw, wide.as_ptr(), options, &mut session));
            api.release(RELEASE_SESSION_OPTIONS, options);
            made.map_err(fail)?;
            let mut allocator: Raw = std::ptr::null_mut();
            let default_allocator: unsafe extern "system" fn(*mut Raw) -> Raw = api.at(DEFAULT_ALLOCATOR);
            api.check(default_allocator(&mut allocator)).map_err(fail)?;
            let name = |index: usize| -> Result<CString, String> {
                let mut raw: *mut c_char = std::ptr::null_mut();
                let get: unsafe extern "system" fn(Raw, usize, Raw, *mut *mut c_char) -> Raw = api.at(index);
                api.check(get(session, 0, allocator, &mut raw))?;
                let owned = CStr::from_ptr(raw).to_owned();
                let free: unsafe extern "system" fn(Raw, Raw) -> Raw = api.at(ALLOCATOR_FREE);
                free(allocator, raw.cast());
                Ok(owned)
            };
            let (input, output) = (name(SESSION_INPUT_NAME).map_err(fail)?, name(SESSION_OUTPUT_NAME).map_err(fail)?);
            let mut memory: Raw = std::ptr::null_mut();
            let cpu: unsafe extern "system" fn(i32, i32, *mut Raw) -> Raw = api.at(CPU_MEMORY_INFO);
            api.check(cpu(1, 0, &mut memory)).map_err(fail)?;
            Ok(Cutout { api, session, memory, input, output })
        }
    }

    /// How much of each pixel of the `width` × `height` RGBA picture is a person, from
    /// 0 to 255.
    pub fn alpha(&mut self, rgba: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
        let (mw, mh) = model_size(width, height);
        let sample = |x: usize, y: usize, k: usize| f32::from(rgba[((y * height / mh).min(height - 1) * width + (x * width / mw).min(width - 1)) * 4 + k]);
        let mut planes = vec![0f32; 3 * mw * mh];
        for k in 0..3 {
            for y in 0..mh {
                for x in 0..mw {
                    planes[(k * mh + y) * mw + x] = sample(x, y, k) / 127.5 - 1.0;
                }
            }
        }
        let api = self.api;
        let fail = |why: String| format!("The cut-out model could not run: {why}");
        let values = unsafe {
            let shape = [1i64, 3, mh as i64, mw as i64];
            let mut tensor: Raw = std::ptr::null_mut();
            let create: unsafe extern "system" fn(Raw, Raw, usize, *const i64, usize, i32, *mut Raw) -> Raw = api.at(CREATE_TENSOR);
            api.check(create(self.memory, planes.as_mut_ptr().cast(), planes.len() * 4, shape.as_ptr(), 4, TENSOR_FLOAT, &mut tensor)).map_err(fail)?;
            let mut result: Raw = std::ptr::null_mut();
            let run: unsafe extern "system" fn(Raw, Raw, *const *const c_char, *const Raw, usize, *const *const c_char, usize, *mut Raw) -> Raw = api.at(RUN);
            let ran = api.check(run(self.session, std::ptr::null_mut(), &self.input.as_ptr(), &tensor, 1, &self.output.as_ptr(), 1, &mut result));
            api.release(RELEASE_VALUE, tensor);
            ran.map_err(fail)?;
            let mut info: Raw = std::ptr::null_mut();
            let shape_of: unsafe extern "system" fn(Raw, *mut Raw) -> Raw = api.at(TENSOR_SHAPE);
            let counted: unsafe extern "system" fn(Raw, *mut usize) -> Raw = api.at(DIMENSIONS_COUNT);
            let dims_of: unsafe extern "system" fn(Raw, *mut i64, usize) -> Raw = api.at(DIMENSIONS);
            let (mut count, mut dims) = (0usize, [0i64; 8]);
            let read = api.check(shape_of(result, &mut info)).and_then(|_| api.check(counted(info, &mut count))).and_then(|_| api.check(dims_of(info, dims.as_mut_ptr(), count.min(8))));
            api.release(RELEASE_SHAPE, info);
            if let Err(why) = read {
                api.release(RELEASE_VALUE, result);
                return Err(fail(why));
            }
            let total: usize = dims[..count.min(8)].iter().map(|d| (*d).max(1) as usize).product();
            let mut data: Raw = std::ptr::null_mut();
            let data_of: unsafe extern "system" fn(Raw, *mut Raw) -> Raw = api.at(TENSOR_DATA);
            let values = api.check(data_of(result, &mut data)).map(|_| std::slice::from_raw_parts(data as *const f32, total).to_vec());
            api.release(RELEASE_VALUE, result);
            values.map_err(fail)?
        };
        if values.len() < mw * mh {
            return Err("The cut-out model gave too little back".to_owned());
        }
        let read = |x: f32, y: f32| {
            let (x, y) = (x.clamp(0.0, (mw - 1) as f32), y.clamp(0.0, (mh - 1) as f32));
            let (x0, y0) = (x as usize, y as usize);
            let (x1, y1) = ((x0 + 1).min(mw - 1), (y0 + 1).min(mh - 1));
            let (tx, ty) = (x - x0 as f32, y - y0 as f32);
            let at = |x: usize, y: usize| values[y * mw + x];
            let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
            top + (at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx - top) * ty
        };
        let mut alpha = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let v = read((x as f32 + 0.5) * mw as f32 / width as f32 - 0.5, (y as f32 + 0.5) * mh as f32 / height as f32 - 0.5);
                alpha.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        Ok(alpha)
    }
}

impl Drop for Cutout {
    fn drop(&mut self) {
        self.api.release(RELEASE_MEMORY_INFO, self.memory);
        self.api.release(RELEASE_SESSION, self.session);
    }
}

/// The model in the build's own `third_party\models`, for the tests.
pub fn test_model() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third_party").join("models").join(MODEL.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_given_to_the_model_in_steps_of_32() {
        assert_eq!(model_size(1920, 1080), (896, 512));
        assert_eq!(model_size(100, 60), (96, 64));
    }

    #[test]
    fn a_figure_on_a_plain_wall_is_kept_and_the_wall_is_not() {
        let model = test_model();
        if !model.is_file() || runtime_dir().is_none() {
            return;
        }
        let (w, h) = (256usize, 256usize);
        let mut picture = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - 128.0, y as f32 - 100.0);
                let head = dx * dx + dy * dy < 30.0 * 30.0;
                let body = (y as f32) > 130.0 && dx.abs() < 55.0 + (y as f32 - 130.0) * 0.3;
                let colour: [u8; 3] = if head { [224, 172, 140] } else if body { [40, 60, 140] } else { [200, 205, 210] };
                picture[(y * w + x) * 4..][..4].copy_from_slice(&[colour[0], colour[1], colour[2], 255]);
            }
        }
        let mut cutout = Cutout::open(&model).unwrap();
        let alpha = cutout.alpha(&picture, w, h).unwrap();
        assert_eq!(alpha.len(), w * h);
        let at = |x: usize, y: usize| alpha[y * w + x];
        assert!(at(128, 200) > at(10, 20), "the body is kept more than the wall: {} vs {}", at(128, 200), at(10, 20));
    }
}
