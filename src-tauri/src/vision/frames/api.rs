//! Make Media Foundation optional at process launch (Windows N). Resolve
//! only the five documented entry points, solely from the OS directory.
use super::media::CODEC;
use anyhow::{Context, Result};
use std::{ffi::c_void, ptr::null_mut};
use windows::{
    core::{s, w, Interface, Type, HRESULT, PCWSTR},
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        Media::MediaFoundation::{
            IMFByteStream, IMFMediaType, IMFSourceReader, MFSTARTUP_NOSOCKET, MF_VERSION,
        },
        System::{
            Com::IStream,
            LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        },
    },
};

struct Module(HMODULE);
impl Module {
    fn open(name: PCWSTR) -> Result<Self> {
        Ok(Self(
            unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.context(CODEC)?,
        ))
    }
}
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

type Raw = *mut c_void;
type Symbol = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type CreateStream = unsafe extern "system" fn(Raw, *mut Raw) -> HRESULT;
type CreateReader = unsafe extern "system" fn(Raw, Raw, *mut Raw) -> HRESULT;
type CreateType = unsafe extern "system" fn(*mut Raw) -> HRESULT;

pub(super) struct Platform {
    _reader: Module,
    _plat: Module,
    shutdown: Shutdown,
    stream: CreateStream,
    reader: CreateReader,
    media_type: CreateType,
}
impl Platform {
    pub fn start() -> Result<Self> {
        let plat = Module::open(w!("mfplat.dll"))?;
        let reader = Module::open(w!("mfreadwrite.dll"))?;
        // Each ABI matches the Windows SDK signature. Modules outlive
        // all calls and the caller drops the COM interfaces before us.
        macro_rules! resolve {
            ($module:ident,$name:literal,$sig:ty) => {
                unsafe {
                    std::mem::transmute::<Symbol, $sig>(
                        GetProcAddress($module.0, s!($name)).context(CODEC)?,
                    )
                }
            };
        }
        let startup = resolve!(plat, "MFStartup", Startup);
        let shutdown = resolve!(plat, "MFShutdown", Shutdown);
        let stream = resolve!(plat, "MFCreateMFByteStreamOnStream", CreateStream);
        let source = resolve!(reader, "MFCreateSourceReaderFromByteStream", CreateReader);
        let media_type = resolve!(plat, "MFCreateMediaType", CreateType);
        unsafe {
            startup(MF_VERSION, MFSTARTUP_NOSOCKET)
                .ok()
                .context(CODEC)?;
        }
        Ok(Self {
            _plat: plat,
            _reader: reader,
            shutdown,
            stream,
            reader: source,
            media_type,
        })
    }

    pub fn source(&self, input: &IStream) -> Result<IMFSourceReader> {
        unsafe {
            let mut raw = null_mut();
            (self.stream)(input.as_raw(), &mut raw).ok()?;
            let stream: IMFByteStream = Type::from_abi(raw)?;
            let mut result = null_mut();
            (self.reader)(stream.as_raw(), null_mut(), &mut result).ok()?;
            Ok(Type::from_abi(result)?)
        }
    }
    pub fn output_type(&self) -> Result<IMFMediaType> {
        unsafe {
            let mut raw = null_mut();
            (self.media_type)(&mut raw).ok()?;
            Ok(Type::from_abi(raw)?)
        }
    }
}
impl Drop for Platform {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}
