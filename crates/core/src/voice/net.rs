//! Runs a small neural network with the ONNX Runtime that is already part
//! of Hukum (the speech detector uses it too).

use std::ffi::CString;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use ort_sys::{
    ONNXTensorElementDataType, OrtAllocatorType, OrtApi, OrtEnv, OrtGetApiBase, OrtLoggingLevel,
    OrtMemType, OrtMemoryInfo, OrtSession, OrtStatusPtr, OrtValue,
};

/// The first version that has everything used here.
const API_VERSION: u32 = 17;

struct Runtime {
    api: &'static OrtApi,
    env: *mut OrtEnv,
    memory: *mut OrtMemoryInfo,
}

// The runtime allows all of this from any thread.
unsafe impl Send for Runtime {}
unsafe impl Sync for Runtime {}

impl Runtime {
    fn get() -> Option<&'static Self> {
        static RUNTIME: OnceLock<Option<Runtime>> = OnceLock::new();
        RUNTIME.get_or_init(Self::new).as_ref()
    }

    fn new() -> Option<Self> {
        unsafe {
            let base = OrtGetApiBase().as_ref()?;
            let api = (base.GetApi)(API_VERSION).as_ref()?;
            let (mut env, mut memory) = (null_mut(), null_mut());
            let quiet = OrtLoggingLevel::ORT_LOGGING_LEVEL_ERROR;
            is_ok(api, (api.CreateEnv)(quiet, c"hukum".as_ptr(), &mut env))?;
            let made = (api.CreateCpuMemoryInfo)(
                OrtAllocatorType::OrtArenaAllocator,
                OrtMemType::OrtMemTypeDefault,
                &mut memory,
            );
            is_ok(api, made)?;
            Some(Self { api, env, memory })
        }
    }
}

fn is_ok(api: &OrtApi, status: OrtStatusPtr) -> Option<()> {
    if status.0.is_null() {
        return Some(());
    }
    unsafe { (api.ReleaseStatus)(status.0) };
    None
}

/// One model with one input and one output, both made of `f32`.
pub struct Net {
    runtime: &'static Runtime,
    session: *mut OrtSession,
    input: CString,
    output: CString,
}

// Used by one thread at a time.
unsafe impl Send for Net {}

impl Net {
    pub fn load(file: &Path, input: &str, output: &str) -> Option<Self> {
        let runtime = Runtime::get()?;
        let api = runtime.api;
        let model = std::fs::read(file).ok()?;
        let (input, output) = (CString::new(input).ok()?, CString::new(output).ok()?);
        unsafe {
            let mut options = null_mut();
            is_ok(api, (api.CreateSessionOptions)(&mut options))?;
            // It runs all the time, so it must stay on one core.
            let _ = is_ok(api, (api.SetIntraOpNumThreads)(options, 1));
            let _ = is_ok(api, (api.SetInterOpNumThreads)(options, 1));
            let mut session = null_mut();
            let made = is_ok(
                api,
                (api.CreateSessionFromArray)(
                    runtime.env,
                    model.as_ptr().cast(),
                    model.len(),
                    options,
                    &mut session,
                ),
            );
            (api.ReleaseSessionOptions)(options);
            made?;
            Some(Self {
                runtime,
                session,
                input,
                output,
            })
        }
    }

    pub fn run(&self, data: &mut [f32], shape: &[i64]) -> Option<Vec<f32>> {
        let expected: i64 = shape.iter().product();
        if usize::try_from(expected).ok()? != data.len() {
            return None;
        }
        let api = self.runtime.api;
        unsafe {
            let mut value: *mut OrtValue = null_mut();
            is_ok(
                api,
                (api.CreateTensorWithDataAsOrtValue)(
                    self.runtime.memory,
                    data.as_mut_ptr().cast(),
                    size_of_val(data),
                    shape.as_ptr(),
                    shape.len(),
                    ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT,
                    &mut value,
                ),
            )?;
            let mut result: *mut OrtValue = null_mut();
            let done = is_ok(
                api,
                (api.Run)(
                    self.session,
                    null(),
                    &self.input.as_ptr(),
                    &value.cast_const(),
                    1,
                    &self.output.as_ptr(),
                    1,
                    &mut result,
                ),
            );
            (api.ReleaseValue)(value);
            done?;
            let copy = self.copy(result);
            (api.ReleaseValue)(result);
            copy
        }
    }

    unsafe fn copy(&self, value: *mut OrtValue) -> Option<Vec<f32>> {
        let api = self.runtime.api;
        unsafe {
            let (mut info, mut count, mut data) = (null_mut(), 0, null_mut());
            is_ok(api, (api.GetTensorTypeAndShape)(value, &mut info))?;
            let counted = is_ok(api, (api.GetTensorShapeElementCount)(info, &mut count));
            (api.ReleaseTensorTypeAndShapeInfo)(info);
            counted?;
            is_ok(api, (api.GetTensorMutableData)(value, &mut data))?;
            Some(std::slice::from_raw_parts(data.cast::<f32>(), count).to_vec())
        }
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        unsafe { (self.runtime.api.ReleaseSession)(self.session) };
    }
}
