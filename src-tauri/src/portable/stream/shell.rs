use super::super::{imp, PortableEntry};
use super::tree::Tree;
use anyhow::{ensure, Result};
use std::io;
use tidy_catalog::intake::portable::{Device, Stream};
use windows::core::Interface;
use windows::Win32::{
    Storage::EnhancedStorage::PKEY_FileName,
    System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, IStream, COINIT_APARTMENTTHREADED,
        STATFLAG_NONAME, STATSTG,
    },
    UI::Shell::{BHID_Stream, IShellItem, IShellItem2},
};

pub(super) struct Sta;
impl Sta {
    pub(super) fn enter() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Sta {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub(in crate::portable) fn original_name(item: &IShellItem) -> Option<String> {
    let item: IShellItem2 = item.cast().ok()?;
    unsafe {
        let value = item.GetString(&PKEY_FileName).ok()?;
        let name = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        name.filter(|s| !s.is_empty())
    }
}

pub(super) struct Shell;
impl Tree for Shell {
    fn children(&mut self, parent: Option<&str>) -> Result<Vec<PortableEntry>> {
        imp::children(parent, true)
    }
}
pub(super) struct Source(pub Vec<String>);

struct Reader(IStream);
impl io::Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = buf.len().min(u32::MAX as usize) as u32;
        let mut got = 0;
        let hr = unsafe { self.0.Read(buf.as_mut_ptr().cast(), count, Some(&mut got)) };
        if hr.is_err() || got > count {
            return Err(io::Error::other("设备数据流读取失败"));
        }
        Ok(got as usize)
    }
}

impl Device for Source {
    fn open(&mut self, index: usize) -> Result<Stream<'_>> {
        let handle = &self.0[index];
        ensure!(!handle.is_empty(), "无法访问设备项目");
        unsafe {
            let item = imp::item_from_handle(handle)?;
            let stream: IStream = item.BindToHandler(None, &BHID_Stream)?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            Ok(Stream {
                bytes: stat.cbSize,
                reader: Box::new(Reader(stream)),
            })
        }
    }
}
