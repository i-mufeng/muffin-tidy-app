//! Opt-in semantic analysis. One engine per task, no runtime in the main process.
#[cfg(test)]
mod bench;
pub(crate) mod cache;
pub(crate) mod deepseek;
pub(crate) mod derivative;
pub(crate) mod encoder;
pub(crate) mod frames;
pub(crate) mod heic;
pub(crate) mod pixels;
#[cfg(test)]
mod reference_tests;
use anyhow::{ensure, Context, Result};
use encoder::{Backend, Pack, Worker};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::Path,
};

pub(crate) fn yield_to_preview(live: &impl Fn() -> bool) -> Result<()> {
    wait_for_preview(live, false)
}

pub(crate) fn throttle_model(live: &impl Fn() -> bool) -> Result<()> {
    wait_for_preview(live, true)
}

// Check the queue and the last completed preview in one critical section.
// During sustained browsing keep a gap for UI work, but let the producer
// and the inference worker make progress between requests.
fn wait_for_preview(live: &impl Fn() -> bool, model: bool) -> Result<()> {
    use std::time::{Duration, Instant};
    let since = Instant::now();
    loop {
        ensure!(live(), "后台分析已停止");
        // A continuously full preview queue must not prevent a producer
        // from ever joining the fair two-slot decoder queue. This does
        // not bypass the permit or its memory limit.
        if since.elapsed() >= Duration::from_secs(1) {
            return Ok(());
        }
        let jobs = crate::IMAGE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
        let quiet = !model
            || since.elapsed() >= Duration::from_millis(320)
            || jobs
                .last_preview
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(90));
        if !jobs.preview_pending() && quiet {
            return Ok(());
        }
        drop(jobs);
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn verified(path: &Path, sha: &str, max: u64) -> Result<File> {
    verified_live(path, sha, max, &|| true)
}
pub(crate) fn verified_live(
    path: &Path,
    sha: &str,
    max: u64,
    live: &impl Fn() -> bool,
) -> Result<File> {
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_file() && info.len() > 0 && info.len() <= max,
        "文件不是可验证的常规文件"
    );
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        ensure!(info.file_attributes() & 0x400 == 0, "不能使用重定向文件");
        opts.share_mode(1);
    }
    let mut file = opts.open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut count = 0u64;
    loop {
        if count.is_multiple_of(8 * 1024 * 1024) {
            ensure!(live(), "已停止读取")
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        ensure!(count <= max, "超出验证上限");
        h.update(&buf[..n]);
    }
    ensure!(
        count == info.len() && hex::encode(h.finalize()) == sha,
        "内容与已登记摘要不符"
    );
    Ok(file)
}

#[derive(Debug)]
pub struct DeviceFailure;
impl std::fmt::Display for DeviceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("本地模型不可用")
    }
}
impl std::error::Error for DeviceFailure {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lane {
    pub backend: Backend,
    pub batch: usize,
}
impl Lane {
    fn slower(self) -> Option<Self> {
        match (self.backend, self.batch) {
            (Backend::Cuda, 4) => Some(Self {
                backend: Backend::Cuda,
                batch: 1,
            }),
            (Backend::Cuda, _) => Some(Self {
                backend: Backend::Cpu,
                batch: 1,
            }),
            (Backend::Cpu, _) => None,
        }
    }
}
#[cfg(test)]
thread_local! {
    pub(crate) static CUDA_OOM_AFTER:std::cell::Cell<Option<usize>>=const{std::cell::Cell::new(None)};
}

pub struct Runner<'a> {
    pack: &'a Pack,
    pub lane: Option<Lane>,
    worker: Option<Worker>,
    pub retries: u32,
    pub computed: usize,
    pub infer_us: u64,
}
impl<'a> Runner<'a> {
    pub fn new(pack: &'a Pack, cuda: bool) -> Self {
        Self {
            pack,
            lane: Some(if cuda && pack.cuda {
                Lane {
                    backend: Backend::Cuda,
                    batch: 4,
                }
            } else {
                Lane {
                    backend: Backend::Cpu,
                    batch: 1,
                }
            }),
            worker: None,
            retries: 0,
            computed: 0,
            infer_us: 0,
        }
    }
    pub fn predict(
        &mut self,
        batch: Vec<Vec<f32>>,
        live: &impl Fn() -> bool,
    ) -> Result<Vec<Vec<f32>>> {
        ensure!(live(), "分析已停止");
        let lane = self.lane.context(DeviceFailure)?;
        #[cfg(test)]
        if lane.backend == Backend::Cuda && CUDA_OOM_AFTER.get().is_some_and(|n| self.computed >= n)
        {
            return Err(DeviceFailure).context("injected CUDA allocation failure");
        }
        if self.worker.is_none() {
            self.worker =
                Some(Worker::launch(self.pack, lane.backend, live).context(DeviceFailure)?);
        }
        let worker = self.worker.as_mut().context(DeviceFailure)?;
        ensure!(
            worker.backend == lane.backend && batch.len() <= lane.batch,
            "推理批次状态不一致"
        );
        let before = worker.micros;
        let out = worker.infer(batch, live).context(DeviceFailure)?;
        self.infer_us = self.infer_us.saturating_add(worker.micros - before);
        self.computed += out.len();
        Ok(out)
    }
    /// Never continue the failed group at the interrupted index on a new EP.
    pub fn retry(&mut self) {
        self.worker = None;
        self.lane = self.lane.and_then(Lane::slower);
        self.retries += 1;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreground_wait_checks_cancellation_before_claiming_work() {
        let _preview = crate::ImagePermit::acquire();
        let checks = std::cell::Cell::new(0u8);
        let result = throttle_model(&|| {
            checks.set(checks.get() + 1);
            checks.get() < 3
        });
        assert!(result.is_err());
        assert_eq!(checks.get(), 3);
    }
    #[test]
    fn no_infinite_device_retries() {
        let start = Lane {
            backend: Backend::Cuda,
            batch: 4,
        };
        let low = start.slower().unwrap();
        assert_eq!(low.batch, 1);
        assert_eq!(low.backend, Backend::Cuda);
        let cpu = low.slower().unwrap();
        assert_eq!(cpu.backend, Backend::Cpu);
        assert_eq!(cpu.slower(), None);
    }
}
