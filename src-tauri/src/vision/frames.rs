//! Two reviewed instants from one bounded video segment. Keep the decoder
//! outside the UI process so a blocking codec cannot exceed the deadline.
use anyhow::{ensure, Result};
use image::RgbImage;

#[cfg(windows)]
mod api;
#[cfg(windows)]
mod avc;
#[cfg(windows)]
mod media;
#[cfg(windows)]
mod worker;
#[cfg(windows)]
pub(crate) use worker::run_worker_if_requested;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
pub(crate) use tests::fixture;
#[cfg(windows)]
mod track;

pub(crate) const DECODER: &str = "mf-nv12-709-srgb-pts-v1";
const MAX_BYTES: usize = 128 * 1024 * 1024;
#[cfg(windows)]
const SECOND: i64 = 10_000_000;
#[cfg(windows)]
const LIMIT: i64 = 10 * SECOND;
#[cfg(windows)]
const MAX_SAMPLES: usize = 300;
#[cfg(windows)]
const MAX_EDGE: u32 = 4096;
#[cfg(windows)]
const MAX_AREA: u32 = 4096 * 2160;

pub(crate) struct Frame {
    pub pixels: RgbImage,
    pub pts_100ns: i64,
    /// Counter-clockwise degrees in the display matrix. Pixels are upright.
    pub rotation: u16,
}

#[cfg(windows)]
fn dimensions(width: u32, height: u32) -> bool {
    (2..=MAX_EDGE).contains(&width)
        && (2..=MAX_EDGE).contains(&height)
        && width.is_multiple_of(2)
        && height.is_multiple_of(2)
        && width * height <= MAX_AREA
}

#[derive(Debug)]
struct FrameError(&'static str);
impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for FrameError {}

pub(crate) fn reason(e: &anyhow::Error) -> Option<&'static str> {
    e.downcast_ref::<FrameError>().map(|e| e.0)
}

pub(crate) fn extract(bytes: &[u8], live: &impl Fn() -> bool) -> Result<[Frame; 2]> {
    // Only explicit frame errors are safe for the UI. Never surface
    // codec diagnostics, system paths or process failure details.
    attempt(bytes, live).map_err(|e| {
        if reason(&e).is_some() {
            e
        } else {
            FrameError("视频解码失败，请检查系统解码器或重新预演纯封面").into()
        }
    })
}

fn attempt(bytes: &[u8], live: &impl Fn() -> bool) -> Result<[Frame; 2]> {
    ensure!(live(), FrameError("取帧已停止"));
    ensure!(
        (8..=MAX_BYTES).contains(&bytes.len()),
        FrameError("视频段为空或超过 128 MiB")
    );
    #[cfg(windows)]
    {
        let frames = worker::extract(bytes, live)?;
        let [a, b] = &frames;
        ensure!(
            a.pts_100ns >= 0 && a.pts_100ns < b.pts_100ns && b.pts_100ns < LIMIT,
            FrameError("帧时间无效或重复")
        );
        ensure!(
            a.rotation == b.rotation && a.pixels.dimensions() == b.pixels.dimensions(),
            FrameError("帧方向或尺寸不一致")
        );
        ensure!(a.pixels != b.pixels, FrameError("两个目标画面重复"));
        ensure!(live(), FrameError("取帧已停止"));
        Ok(frames)
    }
    #[cfg(not(windows))]
    anyhow::bail!(FrameError("当前平台未验证动态取帧"))
}
