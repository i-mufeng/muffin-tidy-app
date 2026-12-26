use anyhow::Result;
use image::DynamicImage;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::{Path, PathBuf};

const THUMB_SIZE: u32 = 320;
const PREVIEW_SIZE: u32 = 2048;
// 每个解码任务的工作预算；全局最多两个任务由 lib.rs 控制。
const DECODE_BUDGET: u64 = 256 * 1024 * 1024;
const MAX_IMAGE_EDGE: u32 = 65_535;

fn checked_image_bytes(width: u32, height: u32, bytes_per_pixel: u64) -> Result<usize> {
    anyhow::ensure!(width > 0 && height > 0, "zero-size image");
    let bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
        .ok_or_else(|| anyhow::anyhow!("image dimensions overflow"))?;
    anyhow::ensure!(bytes <= DECODE_BUDGET, "image exceeds decoding budget");
    Ok(usize::try_from(bytes)?)
}

#[cfg(any(windows, test))]
fn scaled_dimensions(width: u32, height: u32, max_size: u32) -> Result<(u32, u32)> {
    anyhow::ensure!(width > 0 && height > 0 && max_size > 0, "zero-size image");
    let longest = width.max(height);
    if longest <= max_size {
        return Ok((width, height));
    }
    Ok((
        (u64::from(width) * u64::from(max_size) / u64::from(longest)).max(1) as u32,
        (u64::from(height) * u64::from(max_size) / u64::from(longest)).max(1) as u32,
    ))
}

fn decode_image_bounded(input: impl BufRead + Seek) -> Result<DynamicImage> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::new(input).with_guessed_format()?;
    // image 0.25 的 JPEG 解码器构造时会在 limits 生效前 read_to_end。
    // 即使后缀不匹配，也只允许 JPEG 走下方流式路径。
    anyhow::ensure!(
        reader.format() != Some(image::ImageFormat::Jpeg),
        "JPEG 需流式解码"
    );
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(DECODE_BUDGET);
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    checked_image_bytes(width, height, 4)?;
    anyhow::ensure!(
        decoder.total_bytes() <= DECODE_BUDGET,
        "image exceeds decoding budget"
    );
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Extensions the `image` crate can't decode — need WIC on Windows
const NEEDS_WIC: &[&str] = &[
    "heic", "heif", // Apple
    "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", // Canon / Nikon / Sony
    "dng", "orf", "rw2", "raf", "pef", "ptx", "rwl", "srw", // Others
];

// ─────────────────────────── public API ────────────────────────────────────

pub fn get_thumb(path: &Path) -> Result<Vec<u8>> {
    get_jpeg_at_size(path, THUMB_SIZE, Lane::Display)
}

pub(crate) fn preload_thumb(path: &Path) -> Result<Vec<u8>> {
    get_jpeg_at_size(path, THUMB_SIZE, Lane::Batch)
}

/// For full-size preview panel.
pub fn get_preview(path: &Path) -> Result<Vec<u8>> {
    get_jpeg_at_size(path, PREVIEW_SIZE, Lane::Display)
}

#[derive(Clone, Copy)]
enum Lane {
    Display,
    Batch,
}

impl Lane {
    // A long preload or analysis decode should not occupy the pool used by
    // the next click. ImagePermit still bounds total live image buffers to two.
    fn pool(self) -> Result<&'static rayon::ThreadPool> {
        use once_cell::sync::OnceCell;
        static DISPLAY: OnceCell<rayon::ThreadPool> = OnceCell::new();
        static BATCH: OnceCell<rayon::ThreadPool> = OnceCell::new();
        let (pool, name) = match self {
            Self::Display => (&DISPLAY, "display"),
            Self::Batch => (&BATCH, "batch"),
        };
        Ok(pool.get_or_try_init(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                .thread_name(move |i| format!("jpeg-{name}-{i}"))
                .start_handler(move |_| {
                    #[cfg(windows)]
                    if matches!(self, Self::Display) {
                        use windows::Win32::System::Threading::{
                            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
                        };
                        // SAFETY: only these two dedicated display workers use
                        // the current-thread pseudo-handle. No borrowed executor
                        // or global priority changes. Failure leaves normal priority.
                        unsafe {
                            let _ =
                                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                        }
                    }
                })
                .build()
        })?)
    }
}

// ─────────────────────────── internals ─────────────────────────────────────

fn read_cached(cache: &Path, max_size: u32) -> Option<Vec<u8>> {
    use std::io::Read;
    let metadata = std::fs::symlink_metadata(cache).ok()?;
    // 输出只包含 JPEG 像素，不含源文件附属数据。
    let limit = 65536 + u64::from(max_size).pow(2) * 6;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(cache)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > limit || !bytes.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut decoder = jpeg_decoder::Decoder::new(bytes.as_slice());
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    (u32::from(info.width.max(info.height)) <= max_size).then_some(bytes)
}

fn write_cached(cache: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = cache
        .parent()
        .ok_or_else(|| anyhow::anyhow!("无效的缓存路径"))?;
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.persist(cache)?;
    Ok(())
}

fn get_jpeg_at_size(path: &Path, max_size: u32, lane: Lane) -> Result<Vec<u8>> {
    let cache = cache_path_for(path, max_size)?;
    if let Some(bytes) = read_cached(&cache, max_size) {
        return Ok(bytes);
    }
    // 编解码器缺失或媒体损坏，让界面保留已加载的缩略图并显示失败状态。
    let bytes = generate_jpeg(path, max_size, lane)?;
    if cache_path_for(path, max_size)? == cache {
        let _ = write_cached(&cache, &bytes);
    }
    Ok(bytes)
}

fn generate_jpeg(path: &Path, max_size: u32, lane: Lane) -> Result<Vec<u8>> {
    let image = decode_media(path, max_size, false, lane)?;
    match lane {
        Lane::Display => encode_resized(image, max_size),
        Lane::Batch => encode(image, max_size),
    }
}

// Keep analysis and comparison on the same bounded, oriented decode path.
// Never turn a missing codec or a placeholder into a ranking signal.
pub(crate) fn decode_original(path: &Path, max_size: u32) -> Result<DynamicImage> {
    decode_media(path, max_size, true, Lane::Display)
}

pub(crate) fn decode_analysis(path: &Path, max_size: u32) -> Result<DynamicImage> {
    decode_media(path, max_size, true, Lane::Batch)
}

fn decode_media(
    path: &Path,
    max_size: u32,
    require_oriented_still: bool,
    lane: Lane,
) -> Result<DynamicImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    anyhow::ensure!(
        !require_oriented_still || !crate::scanner::VDO_EXTS.contains(&ext.as_str()),
        "视频预览不能用于原图比较"
    );
    let mut input = BufReader::new(std::fs::File::open(path)?);
    // JPEG 可能附带任意长度的动态视频。先按文件头分流，失败时禁止回退到整文件读取。
    if input.fill_buf()?.starts_with(&[0xff, 0xd8]) {
        return lane
            .pool()?
            .install(move || decode_jpeg_scaled(input, max_size));
    }

    // 视频：Windows Shell 缩略图提供程序提取代表帧（资源管理器同款机制）
    #[cfg(windows)]
    if crate::scanner::VDO_EXTS.contains(&ext.as_str()) {
        return decode_video_frame_with_shell(path, max_size);
    }

    // 通用格式（PNG、WebP、GIF、TIFF、BMP）。
    if !NEEDS_WIC.contains(&ext.as_str()) {
        if let Ok(img) = decode_image_bounded(input) {
            return Ok(img);
        }
    }

    // Windows WIC — HEIC / RAW，及任何已安装编解码器的格式
    // A WIC codec may already apply its container rotation. Without verifiable
    // orientation, keep the normal preview but skip scoring and preference edits.
    anyhow::ensure!(!require_oriented_still, "无法确认原图方向，仅支持普通预览");
    #[cfg(windows)]
    {
        if let Ok(img) = decode_with_wic(path, max_size) {
            return Ok(img);
        }
    }

    anyhow::bail!("无法解码媒体预览")
}

/// JPEG DCT 降采样解码：jpeg-decoder 在解码时直接降到 ≥max_size 的最近 1/2ⁿ，
/// 输出按 DCT 缩小；渐进 JPEG 仍可能分配原图系数，因此另设原图预算。
fn check_progressive_budget(source: (u16, u16), scaled: (u16, u16), components: u64) -> Result<()> {
    // Progressive scans may retain all i16 coefficient blocks and queue
    // another component's rows for completion. Account for full-resolution
    // blocks even when DCT scaling produces a much smaller preview.
    let padded = |n: u16| u64::from(n).div_ceil(8) * 8;
    let blocks = padded(source.0) * padded(source.1);
    let pixels = padded(scaled.0) * padded(scaled.1);
    let working_bytes = 2 * (components + 1) * blocks + 2 * components * pixels;
    anyhow::ensure!(
        working_bytes <= DECODE_BUDGET,
        "progressive JPEG exceeds decoding budget"
    );
    Ok(())
}

fn decode_jpeg_scaled(input: impl Read, max_size: u32) -> Result<DynamicImage> {
    use jpeg_decoder::{Decoder, PixelFormat};

    // 同时给压缩数据及可能被保留的 ICC / APP 段设上限。
    let mut dec = Decoder::new(input.take(DECODE_BUDGET / 2));
    dec.set_max_decoding_buffer_size(DECODE_BUDGET as usize);
    dec.read_info()?;
    let info = dec.info().ok_or_else(|| anyhow::anyhow!("no jpeg info"))?;
    // RGB 渐进 JPEG 的系数可能达到每像素 6 字节；留在同一任务预算内。
    if info.coding_process != jpeg_decoder::CodingProcess::DctSequential {
        checked_image_bytes(u32::from(info.width), u32::from(info.height), 8)?;
    }

    // 请求目标边长；scale 返回实际输出尺寸（按 DCT 取最近的 1/2ⁿ）
    let target = max_size.min(u16::MAX as u32) as u16;
    let (w, h) = dec.scale(target, target)?;
    checked_image_bytes(u32::from(w), u32::from(h), 4)?;
    if info.coding_process == jpeg_decoder::CodingProcess::DctProgressive {
        let components = match info.pixel_format {
            PixelFormat::CMYK32 => 4,
            PixelFormat::RGB24 => 3,
            PixelFormat::L8 | PixelFormat::L16 => 1,
        };
        check_progressive_budget((info.width, info.height), (w, h), components)?;
    }
    let mut data = dec.decode()?;
    let orientation = dec
        .exif_data()
        .and_then(image::metadata::Orientation::from_exif_chunk);

    let (w, h) = (w as u32, h as u32);
    let img = match info.pixel_format {
        PixelFormat::RGB24 => image::RgbImage::from_raw(w, h, data).map(DynamicImage::ImageRgb8),
        PixelFormat::L8 => image::GrayImage::from_raw(w, h, data).map(DynamicImage::ImageLuma8),
        PixelFormat::L16 => {
            // jpeg-decoder 返回原生字节序的灰度样本。
            for i in 0..data.len() / 2 {
                data[i] = (u16::from_ne_bytes([data[2 * i], data[2 * i + 1]]) >> 8) as u8;
            }
            data.truncate(data.len() / 2);
            image::GrayImage::from_raw(w, h, data).map(DynamicImage::ImageLuma8)
        }
        PixelFormat::CMYK32 => {
            // 在已缩小的缓冲区内转换，不再为整张照片分配另一份像素。
            for i in 0..data.len() / 4 {
                let k = 255 - u16::from(data[i * 4 + 3]);
                for j in 0..3 {
                    data[i * 3 + j] = (((255 - u16::from(data[i * 4 + j])) * k + 127) / 255) as u8;
                }
            }
            data.truncate(data.len() / 4 * 3);
            image::RgbImage::from_raw(w, h, data).map(DynamicImage::ImageRgb8)
        }
    };
    let mut img = img.ok_or_else(|| anyhow::anyhow!("unsupported jpeg pixel format"))?;
    if let Some(orientation) = orientation {
        img.apply_orientation(orientation);
    }
    Ok(img)
}

pub(crate) fn encode_resized(img: DynamicImage, max_size: u32) -> Result<Vec<u8>> {
    Lane::Display.pool()?.install(move || encode(img, max_size))
}

fn encode(img: DynamicImage, max_size: u32) -> Result<Vec<u8>> {
    const QUALITY: u8 = 82;
    // 解码侧已降采样，这里只是精修到目标边长（小图缩放，开销很低）
    let thumb = if img.width() > max_size || img.height() > max_size {
        img.thumbnail(max_size, max_size)
    } else {
        img
    };
    let mut buf = Vec::new();
    if let Some(rgb) = thumb.as_rgb8() {
        // Common preview path. Runtime AVX2 detection falls back to scalar
        // encoding. Keep full chroma resolution even at quality below 90.
        let mut enc = jpeg_encoder::Encoder::new(&mut buf, QUALITY);
        enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
        enc.encode(
            rgb.as_raw(),
            rgb.width().try_into()?,
            rgb.height().try_into()?,
            jpeg_encoder::ColorType::Rgb,
        )?;
    } else {
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, QUALITY);
        thumb.write_with_encoder(enc)?;
    }
    Ok(buf)
}

fn cache_path_for(path: &Path, max_size: u32) -> Result<PathBuf> {
    let key = crate::scanner::revision(path, None)?;
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(key.as_bytes());
    let digest = hex::encode(hash.finalize());
    Ok(std::env::temp_dir()
        .join("mtidy-thumbs")
        .join(format!("v3_{digest}_{max_size}.jpg")))
}

#[cfg(test)]
fn placeholder_jpeg(size: u32) -> Vec<u8> {
    let s = size.max(1);
    let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(s, s, image::Rgb([48, 48, 48])));
    let mut buf = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut buf),
        image::ImageFormat::Jpeg,
    )
    .unwrap_or_default();
    buf
}

// ─────────────────────────── Windows Shell：视频首帧 ────────────────────────

// 并发任务会复用工作线程。S_FALSE 也要与一次 CoUninitialize 配平。
#[cfg(windows)]
struct ComGuard;

#[cfg(windows)]
impl ComGuard {
    fn enter() -> windows::core::Result<Self> {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
}

/// 用 Windows Shell 缩略图提供程序提取视频代表帧（资源管理器同款机制）。
/// 覆盖系统已安装编解码器支持的视频格式；与 WIC 共用同线程 MTA 模型。
#[cfg(windows)]
fn decode_video_frame_with_shell(path: &Path, max_size: u32) -> Result<DynamicImage> {
    use windows::{
        core::HSTRING,
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::{
                DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
                BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
            },
            UI::Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT,
                SIIGBF_THUMBNAILONLY,
            },
        },
    };

    // 函数任意路径返回都释放 HBITMAP
    struct BmpGuard(HBITMAP);
    impl Drop for BmpGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }

    unsafe {
        let _com = ComGuard::enter()?;

        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF8 path"))?;
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path_str), None)?;

        // THUMBNAILONLY：拿不到视频帧就失败，绝不退化成文件类型图标
        let size = SIZE {
            cx: max_size as i32,
            cy: max_size as i32,
        };
        let hbmp = factory.GetImage(size, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)?;
        let _guard = BmpGuard(hbmp);

        // 位图真实尺寸（系统按宽高比缩放，未必等于请求值）
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(hbmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut _),
        );
        anyhow::ensure!(got != 0, "GetObjectW failed");
        anyhow::ensure!(
            bm.bmWidth > 0 && bm.bmHeight > 0,
            "invalid shell thumbnail dimensions"
        );
        let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);

        // 32bpp top-down BI_RGB 取像素（内存字节序 BGRA）
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w as i32;
        bmi.bmiHeader.biHeight = -(h as i32); // 负值 = top-down，行序正常
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;

        let mut pixels = vec![0u8; checked_image_bytes(w, h, 4)?];
        let hdc = GetDC(None);
        anyhow::ensure!(!hdc.is_invalid(), "GetDC failed");
        let lines = GetDIBits(
            hdc,
            hbmp,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);
        anyhow::ensure!(lines as u32 == h, "GetDIBits incomplete");

        // BGRA → RGBA，并强制不透明
        for px in pixels.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 255;
        }

        let buf = image::RgbaImage::from_raw(w, h, pixels)
            .ok_or_else(|| anyhow::anyhow!("shell frame buffer mismatch"))?;
        Ok(DynamicImage::ImageRgba8(buf))
    }
}

// ─────────────────────────── Windows WIC ───────────────────────────────────

#[cfg(windows)]
fn decode_with_wic(path: &Path, max_size: u32) -> Result<DynamicImage> {
    use windows::{
        core::HSTRING,
        Win32::{
            Graphics::Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICFormatConverter,
                IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
                WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
            },
            System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        },
    };

    unsafe {
        let _com = ComGuard::enter()?;

        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;

        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF8 path"))?;
        let decoder = factory.CreateDecoderFromFilename(
            &HSTRING::from(path_str),
            None,
            windows::Win32::Foundation::GENERIC_ACCESS_RIGHTS(0x8000_0000u32),
            WICDecodeMetadataCacheOnDemand,
        )?;

        let frame = decoder.GetFrame(0)?;

        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h)?;
        anyhow::ensure!(w > 0 && h > 0, "WIC: zero-size frame");

        // 在 CopyPixels 之前缩放 WIC 源，应用层只分配目标尺寸 RGBA。
        let (w, h) = scaled_dimensions(w, h, max_size)?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let converter: IWICFormatConverter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;

        let stride = w
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("WIC stride overflow"))?;
        let mut pixels = vec![0u8; checked_image_bytes(w, h, 4)?];
        converter.CopyPixels(std::ptr::null(), stride, &mut pixels)?;

        let buf = image::RgbaImage::from_raw(w, h, pixels)
            .ok_or_else(|| anyhow::anyhow!("WIC: buffer size mismatch"))?;
        Ok(DynamicImage::ImageRgba8(buf))
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn rejects_oversized_allocations_and_zero_dimensions() {
        assert!(checked_image_bytes(100_000, 100_000, 4).is_err());
        assert!(checked_image_bytes(u32::MAX, u32::MAX, 8).is_err());
        assert!(checked_image_bytes(0, 10, 4).is_err());
        assert_eq!(
            checked_image_bytes(2048, 2048, 4).unwrap(),
            16 * 1024 * 1024
        );
    }

    #[test]
    fn scales_large_frames_before_rgba_allocation() {
        assert_eq!(scaled_dimensions(12_000, 8_000, 320).unwrap(), (320, 213));
        assert_eq!(
            scaled_dimensions(8_000, 12_000, 2048).unwrap(),
            (1365, 2048)
        );
        assert_eq!(scaled_dimensions(u32::MAX, 1, 320).unwrap(), (320, 1));
        assert_eq!(scaled_dimensions(20, 10, 320).unwrap(), (20, 10));
        assert!(scaled_dimensions(0, 100, 320).is_err());
    }

    #[test]
    fn bounded_decoder_rejects_large_bmp_header_without_pixel_allocation() {
        // A minimal BMP claiming a huge image; no huge fixture or pixel allocation required.
        let path = std::env::temp_dir().join(format!("tidy-oversize-{}.bmp", std::process::id()));
        let mut bmp = vec![0u8; 54];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&100_000i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&100_000i32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        std::fs::write(&path, bmp).unwrap();
        let result = decode_image_bounded(BufReader::new(std::fs::File::open(&path).unwrap()));
        let _ = std::fs::remove_file(path);
        let error = result.unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<image::ImageError>(),
                Some(image::ImageError::Limits(_))
            ) || error.to_string().contains("Image too large"),
            "{error}"
        );
    }

    #[test]
    fn jpeg_failure_never_reads_the_tail_or_uses_the_generic_decoder() {
        let header = [0xff, 0xd8, 0xff, 0xd9];
        // 探测格式后不能调用 image 的 JPEG 解码器。
        let mut padded = [0; 128];
        padded[..4].copy_from_slice(&header);
        let mut input = std::io::Cursor::new(padded);
        let err = decode_image_bounded(&mut input).unwrap_err();
        assert!(err.to_string().contains("JPEG 需流式解码"));
        assert!(input.position() < padded.len() as u64);
        input.rewind().unwrap();
        assert!(decode_jpeg_scaled(&mut input, 320).is_err());
        assert_eq!(input.position(), 4);

        let dir = tempfile::tempdir().unwrap();
        for name in ["large.jpg", "large.png", "large.mov"] {
            let path = dir.path().join(name);
            std::fs::write(&path, header).unwrap();
            let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_len(1024 * 1024).unwrap();
            drop(file);
            assert!(generate_jpeg(&path, 320, Lane::Display).is_err());
        }
    }

    #[test]
    fn jpeg_thumbnail_remains_within_requested_dimensions() {
        let path = std::env::temp_dir().join(format!("tidy-scaled-{}.jpg", std::process::id()));
        image::RgbImage::from_pixel(1600, 1000, image::Rgb([80, 120, 160]))
            .save(&path)
            .unwrap();
        let result = generate_jpeg(&path, 320, Lane::Display);
        let _ = std::fs::remove_file(path);
        let decoded = image::load_from_memory(&result.unwrap()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (320, 200));
    }
    #[test]
    fn progressive_budget_accounts_for_cmyk_rows_and_scaled_planes() {
        assert!(check_progressive_budget((5800, 5700), (725, 713), 4).is_err());
        assert!(check_progressive_budget((6000, 4000), (3000, 2000), 3).is_ok());
        assert!(check_progressive_budget((6000, 4000), (6000, 4000), 3).is_err());
        assert!(check_progressive_budget((65535, 65535), (1, 1), 1).is_err());
    }

    #[test]
    fn batch_and_display_use_separate_workers_with_identical_jpeg_output() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("burst.jpg");
        let src = image::RgbImage::from_fn(1600, 1000, |x, y| {
            image::Rgb([(x / 7) as u8, (y / 4) as u8, ((x + y) / 8) as u8])
        });
        src.save(&path)?;
        assert!(!std::ptr::eq(Lane::Display.pool()?, Lane::Batch.pool()?));
        std::thread::scope(|s| -> Result<()> {
            let preloader = s.spawn(|| generate_jpeg(&path, THUMB_SIZE, Lane::Batch));
            let preview = generate_jpeg(&path, THUMB_SIZE, Lane::Display)?;
            assert_eq!(preview, preloader.join().expect("preloader")?);
            Ok(())
        })?;
        let analysis = decode_analysis(&path, 512)?;
        assert_eq!(decode_original(&path, 512)?.as_bytes(), analysis.as_bytes());
        Ok(())
    }

    #[test]
    fn rgb_previews_keep_full_chroma_and_partial_blocks() {
        let color = [21u8, 108, 212];
        for (width, height) in [(1, 1), (7, 15), (33, 19), (319, 199)] {
            let image = image::RgbImage::from_pixel(width, height, image::Rgb(color));
            let bytes = encode_resized(DynamicImage::ImageRgb8(image), THUMB_SIZE).unwrap();
            // Baseline SOF0 contains three components, each sampled 1×1.
            let start = bytes.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
            assert_eq!(bytes[start + 9], 3);
            for offset in [11, 14, 17] {
                assert_eq!(bytes[start + offset], 0x11);
            }
            let decoded = image::load_from_memory(&bytes).unwrap().into_rgb8();
            assert_eq!(decoded.dimensions(), (width, height));
            for pixel in decoded.pixels() {
                assert!(pixel
                    .0
                    .into_iter()
                    .zip(color)
                    .all(|(x, y)| x.abs_diff(y) <= 3));
            }
        }
    }

    #[test]
    fn jpeg_exif_orientation_is_applied_to_preview() {
        let path = std::env::temp_dir().join(format!("tidy-oriented-{}.jpg", std::process::id()));
        let mut encoded = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            80,
            40,
            image::Rgb([80, 120, 160]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut encoded),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
        // EXIF little-endian TIFF: Orientation = 6 (90 degrees clockwise).
        let exif: &[u8] = &[
            b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1,
            0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut jpeg = encoded[..2].to_vec();
        jpeg.extend_from_slice(&[0xff, 0xe1]);
        jpeg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(exif);
        jpeg.extend_from_slice(&encoded[2..]);
        std::fs::write(&path, jpeg).unwrap();
        let result = generate_jpeg(&path, 2048, Lane::Display);
        let _ = std::fs::remove_file(path);
        let decoded = image::load_from_memory(&result.unwrap()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (40, 80));
    }

    #[test]
    fn undecodable_media_returns_error_without_cached_placeholder() {
        let sample = tempfile::Builder::new().suffix(".jpg").tempfile().unwrap();
        std::fs::write(sample.path(), b"not a JPEG").unwrap();
        for size in [THUMB_SIZE, PREVIEW_SIZE] {
            assert!(get_jpeg_at_size(sample.path(), size, Lane::Display).is_err());
            assert!(!cache_path_for(sample.path(), size).unwrap().exists());
        }
    }

    #[test]
    fn cache_rejects_partial_oversized_and_truncated_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.jpg");
        let valid = placeholder_jpeg(80);
        write_cached(&path, &valid).unwrap();
        assert_eq!(read_cached(&path, 80), Some(valid.clone()));
        assert_eq!(read_cached(&path, 40), None);
        std::fs::write(&path, &valid[..valid.len() - 2]).unwrap();
        assert_eq!(read_cached(&path, 80), None);
        std::fs::write(&path, [0xff, 0xd8, 0xff, 0xd9]).unwrap();
        assert_eq!(read_cached(&path, 80), None);
        write_cached(&path, &valid).unwrap();
        assert_eq!(read_cached(&path, 80), Some(valid));
    }

    #[test]
    fn same_mtime_different_length_invalidates_cache() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let ts = filetime::FileTime::from_unix_time(1000, 1234);
        filetime::set_file_mtime(file.path(), ts).unwrap();
        let before = cache_path_for(file.path(), THUMB_SIZE).unwrap();
        std::fs::write(file.path(), [1]).unwrap();
        filetime::set_file_mtime(file.path(), ts).unwrap();
        assert_ne!(cache_path_for(file.path(), THUMB_SIZE).unwrap(), before);
    }
}
