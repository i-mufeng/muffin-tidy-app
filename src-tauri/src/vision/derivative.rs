//! A review cover is a new baseline JPEG. Never encode from the OS thumbnail
//! cache, a reopened pathname or an unverified staging file.
use super::{pixels::srgb, verified_live};
use anyhow::{ensure, Context, Result};
use image::{
    codecs::jpeg::{JpegDecoder, JpegEncoder},
    codecs::png::PngDecoder,
    imageops::{self, FilterType},
    DynamicImage, ImageDecoder, Limits, Rgb, RgbImage,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Cursor, Read, Seek},
    path::Path,
    sync::Arc,
};

pub(crate) const POLICY: &str =
    "static-v1:jpeg-png-exif-icc-srgb-alpha128:full-lanczos3-1280-1024-800:jpeg82-image02510";
const MAX_JPEG: usize = 512 * 1024;
const MAX_STATIC: u64 = 96 * 1024 * 1024;
const MAX_SOURCE: u64 = 512 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Cover {
    pub jpeg: Arc<[u8]>,
    pub sha: String,
    pub width: u32,
    pub height: u32,
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

impl Cover {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.jpeg.len() <= MAX_JPEG
                && self.width.max(self.height) <= 1280
                && self.width.min(self.height) > 0,
            "送评成品尺寸无效"
        );
        ensure!(digest(&self.jpeg) == self.sha, "送评成品已变化");
        let info = inspect_jpeg(&self.jpeg, true)?;
        ensure!(
            info.end == self.jpeg.len() && info.size == (self.width, self.height),
            "送评成品不完整"
        );
        Ok(())
    }
}

pub(crate) fn verify(path: &Path, sha: &str, live: &impl Fn() -> bool) -> Result<File> {
    verified_live(path, sha, MAX_SOURCE, live)
        .map_err(|_| anyhow::anyhow!("原件不可用、已变化或已停止预演"))
}

#[cfg(test)]
fn derive(path: &Path, sha: &str, live: &impl Fn() -> bool) -> Result<Cover> {
    let mut input = verify(path, sha, live)?;
    from_file(&mut input, path, live)
}
pub(crate) fn from_file(input: &mut File, path: &Path, live: &impl Fn() -> bool) -> Result<Cover> {
    input.rewind()?;
    ensure!(live(), "已停止预演");
    let mut bytes = Vec::new();
    input.take(MAX_STATIC + 1).read_to_end(&mut bytes)?;
    ensure!(live(), "已停止预演");
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let rgb = if ext == "heic" {
        ensure!(bytes.len() as u64 <= MAX_STATIC, "HEIC 文件超限");
        super::heic::decode(&bytes)?
    } else {
        decode(&bytes, &ext)?
    };
    ensure!(live(), "已停止预演");
    let cover = encode(&rgb)?;
    ensure!(live(), "已停止预演");
    Ok(cover)
}

fn limits() -> Limits {
    let mut limit = Limits::default();
    limit.max_image_width = Some(24576);
    limit.max_image_height = Some(24576);
    limit.max_alloc = Some(256 * 1024 * 1024);
    limit
}

fn decode(bytes: &[u8], extension: &str) -> Result<RgbImage> {
    let mut decoder: Box<dyn ImageDecoder + '_>;
    let tagged = match extension {
        "jpg" | "jpeg" => {
            // Bound the decoder to the primary JPEG. A motion trailer is never an input.
            let info = inspect_jpeg(bytes, false)?;
            ensure!(info.end <= MAX_STATIC as usize, "静态主图超出预算");
            decoder = Box::new(JpegDecoder::new(Cursor::new(&bytes[..info.end]))?);
            info.icc
        }
        "png" => {
            ensure!(bytes.len() <= MAX_STATIC as usize, "PNG 超出预算");
            let (icc, transparent) = inspect_png(bytes)?;
            let png = PngDecoder::with_limits(Cursor::new(bytes), limits())?;
            ensure!(
                !transparent || png.color_type().has_alpha(),
                "PNG 透明度无法验证"
            );
            ensure!(!png.is_apng()?, "不支持动画 PNG");
            decoder = Box::new(png);
            icc
        }
        _ => anyhow::bail!("不支持此类型"),
    };
    decoder.set_limits(limits())?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w.min(h) > 0
            && u64::from(w) * u64::from(h) <= 50_000_000
            && decoder.total_bytes() <= 256 * 1024 * 1024,
        "超出解码预算"
    );
    let orientation = decoder.orientation()?;
    let icc = decoder.icc_profile()?;
    ensure!(tagged == icc.is_some(), "不能验证颜色配置");
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    // Fixed neutral alpha composition precedes any resampling.
    srgb(image, icc.as_deref())
}

fn inspect_png(data: &[u8]) -> Result<(bool, bool)> {
    ensure!(data.starts_with(b"\x89PNG\r\n\x1a\n"), "PNG 文件头错误");
    let mut tail = &data[8..];
    let mut icc = false;
    let mut srgb = false;
    let mut transparent = false;
    let mut pixels = false;
    let mut custom = false;
    while tail.len() >= 12 {
        let size = u32::from_be_bytes(tail[..4].try_into()?) as usize;
        ensure!(size <= tail.len() - 12, "PNG 数据不完整");
        let chunk = &tail[8..8 + size];
        ensure!(
            crc32fast::hash(&tail[4..8 + size])
                == u32::from_be_bytes(tail[8 + size..12 + size].try_into()?),
            "PNG 块校验失败"
        );
        match &tail[4..8] {
            b"IDAT" => pixels = true,
            b"tRNS" => {
                ensure!(!transparent && !pixels && size > 0, "透明度不明确");
                transparent = true;
            }
            b"acTL" | b"fcTL" | b"fdAT" => anyhow::bail!("不支持动画 PNG"),
            b"cICP" | b"mDCv" | b"cLLi" => anyhow::bail!("未知的高动态范围颜色"),
            b"iCCP" => {
                ensure!(!icc, "重复颜色配置");
                icc = true;
            }
            b"sRGB" => {
                ensure!(!srgb && chunk.len() == 1 && chunk[0] <= 3, "无效颜色空间");
                srgb = true;
            }
            b"gAMA" => custom |= chunk != 45455u32.to_be_bytes(),
            b"cHRM" => {
                custom |= chunk
                    != [31270u32, 32900, 64000, 33000, 30000, 60000, 15000, 6000]
                        .map(u32::to_be_bytes)
                        .as_flattened()
            }
            b"IEND" => {
                ensure!(
                    size == 0 && tail.len() == 12 && !(icc && srgb) && (!custom || icc || srgb),
                    "PNG 数据或颜色不明确"
                );
                return Ok((icc, transparent));
            }
            _ => (),
        }
        tail = &tail[12 + size..];
    }
    anyhow::bail!("PNG 数据不完整")
}

struct JpegInfo {
    end: usize,
    size: (u32, u32),
    icc: bool,
}
fn word(s: &[u8]) -> usize {
    u16::from_be_bytes([s[0], s[1]]) as usize
}

// Parse through scan data, including stuffed bytes and restart markers. A raw
// search for FF D9 could instead find a thumbnail inside EXIF or an ICC blob.
fn inspect_jpeg(data: &[u8], product: bool) -> Result<JpegInfo> {
    ensure!(data.starts_with(&[255, 216]), "JPEG 文件头错误");
    let mut pos = 2;
    let mut scan = false;
    let mut scans = 0;
    let mut size = None;
    let mut icc = false;
    let mut jfif = false;
    let mut huffman = false;
    let mut quant = false;
    while pos < data.len() {
        if scan && data[pos] != 255 {
            pos += 1;
            continue;
        }
        ensure!(data[pos] == 255, "JPEG 段标识错误");
        while data.get(pos) == Some(&255) {
            pos += 1;
        }
        let code = *data.get(pos).context("JPEG 段截断")?;
        pos += 1;
        if scan && matches!(code, 0 | 0xd0..=0xd7) {
            continue;
        }
        if code == 0xd9 {
            ensure!(
                scans > 0
                    && (!product
                        || (scan && jfif && huffman && quant && scans == 1 && pos == data.len())),
                "JPEG 成品段缺失或尾部异常"
            );
            return Ok(JpegInfo {
                end: pos,
                size: size.context("无帧尺寸")?,
                icc,
            });
        }
        ensure!(pos + 2 <= data.len(), "JPEG 段长度缺失");
        let n = word(&data[pos..]);
        ensure!(n >= 2 && pos + n <= data.len(), "JPEG 段长度错误");
        let body = &data[pos + 2..pos + n];
        pos += n;
        scan = false;
        match code {
            0xc0..=0xc2 => {
                ensure!(
                    (!product || code == 0xc0)
                        && size.is_none()
                        && body.len() >= 6
                        && body[0] == 8
                        && matches!(body[5], 1 | 3)
                        && body.len() == 6 + 3 * usize::from(body[5]),
                    "不支持此 JPEG 帧"
                );
                size = Some((word(&body[3..]) as u32, word(&body[1..]) as u32));
            }
            0xc4 => huffman = true,
            0xdb => quant = true,
            0xda => {
                ensure!(
                    size.is_some()
                        && !body.is_empty()
                        && body.len() == 4 + 2 * usize::from(body[0]),
                    "无效 JPEG 扫描"
                );
                scans += 1;
                scan = true;
            }
            0xe0 if product => {
                ensure!(
                    !jfif
                        && body.len() == 14
                        && body.starts_with(b"JFIF\0")
                        && body[12..] == [0, 0],
                    "成品不能携带缩略图"
                );
                jfif = true;
            }
            0xe2 if !product && body.starts_with(b"ICC_PROFILE\0") => icc = true,
            0xe0..=0xef | 0xfe | 0xdd if !product => (),
            _ => anyhow::bail!("不支持的 JPEG 段"),
        }
    }
    anyhow::bail!("JPEG 缺少结束标记")
}

pub(crate) fn encode(rgb: &RgbImage) -> Result<Cover> {
    let mut prev = 0;
    for bound in [1280, 1024, 800] {
        let long = rgb.width().max(rgb.height());
        let edge = long.min(bound);
        if edge == prev {
            continue;
        }
        prev = edge;
        let scaled;
        let output = if long <= bound {
            rgb
        } else {
            let side = |n| {
                ((u64::from(n) * u64::from(edge) + u64::from(long) / 2) / u64::from(long)).max(1)
                    as u32
            };
            scaled = imageops::resize(
                rgb,
                side(rgb.width()),
                side(rgb.height()),
                FilterType::Lanczos3,
            );
            &scaled
        };
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 82).encode_image(output)?;
        if jpeg.len() <= MAX_JPEG {
            let cover = Cover {
                sha: digest(&jpeg),
                jpeg: jpeg.into(),
                width: output.width(),
                height: output.height(),
            };
            cover.validate()?;
            return Ok(cover);
        }
    }
    anyhow::bail!("送评封面仍超过 512 KiB")
}

/// Four deterministic local pilot samples, unrelated to the user's library.
pub(crate) fn synthetic(index: usize) -> Result<Cover> {
    ensure!(index < 4, "无效的试点样本");
    let (cx, cy, radius) = [
        (175, 170, 100),
        (235, 163, 91),
        (102, 192, 68),
        (445, 212, 94),
    ][index];
    let rgb = RgbImage::from_fn(512, 336, |x, y| {
        let d = (x as i32 - cx).pow(2) + (y as i32 - cy).pow(2);
        if d < radius * radius {
            Rgb([240, 151, 53])
        } else if y > 249 {
            Rgb([35, 77, 65])
        } else {
            Rgb([36 + (x / 8) as u8, 85 + (y / 4) as u8, 167])
        }
    });
    encode(&rgb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, ImageFormat, Rgba, RgbaImage};
    use std::fs;

    fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![255, marker];
        bytes.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn strips_position_icc_thumbnail_comments_and_motion_after_rotating() -> Result<()> {
        let rgb = RgbImage::from_fn(80, 50, |x, _| {
            Rgb(if x < 40 { [246, 4, 4] } else { [2, 2, 246] })
        });
        let mut bytes = vec![];
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 92);
        let mut exif = vec![
            73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        exif.extend_from_slice(b"GPSLatitude=31\0\xff\xd9");
        encoder.set_exif_metadata(exif)?;
        encoder.set_icc_profile(moxcms::ColorProfile::new_srgb().encode()?)?;
        encoder.encode_image(&rgb)?;
        bytes.splice(
            2..2,
            segment(0xe1, b"http://ns.adobe.com/xap/1.0/\0Private-XMP"),
        );
        bytes.splice(2..2, segment(0xfe, b"Private-comment"));
        bytes.extend_from_slice(b"\0\0\0\x18ftypmp42Private-video");
        bytes.resize(1_000_000, 3);
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("Private-asset.JPEG");
        fs::write(&path, &bytes)?;
        let sha = digest(&bytes);
        let c = derive(&path, &sha, &|| true)?;
        c.validate()?;
        assert_eq!(digest(&fs::read(&path)?), sha);
        assert_eq!((c.width, c.height), (50, 80));
        for tag in ["Exif", "GPS", "Private", "ftyp", "ICC_PROFILE", "XMP"] {
            assert!(!c.jpeg.windows(tag.len()).any(|s| s == tag.as_bytes()));
        }
        let mut out = JpegDecoder::new(Cursor::new(c.jpeg.as_ref()))?;
        assert!(
            out.icc_profile()?.is_none()
                && out.exif_metadata()?.is_none()
                && out.xmp_metadata()?.is_none()
        );
        let image = DynamicImage::from_decoder(out)?.into_rgb8();
        assert!(image.get_pixel(24, 10)[0] > 200 && image.get_pixel(24, 70)[2] > 200);
        // Changes confined to the unsent trailer are still content changes.
        let stamp = path.metadata()?.modified()?;
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, &bytes)?;
        File::options()
            .write(true)
            .open(&path)?
            .set_modified(stamp)?;
        assert!(derive(&path, &sha, &|| true).is_err());
        assert!(derive(&path, &digest(&bytes), &|| false).is_err());
        Ok(())
    }

    fn png(hidden: [u8; 3]) -> Result<Vec<u8>> {
        let rgba = RgbaImage::from_fn(1296, 96, |x, y| {
            if (x + y) % 2 == 0 {
                Rgba([hidden[0], hidden[1], hidden[2], 0])
            } else {
                Rgba([23, 125, 82, 255])
            }
        });
        let mut out = Cursor::new(vec![]);
        rgba.write_to(&mut out, ImageFormat::Png)?;
        Ok(out.into_inner())
    }

    #[test]
    fn transparency_cannot_be_silently_ignored() -> Result<()> {
        let mut image = Cursor::new(vec![]);
        RgbImage::from_pixel(16, 16, Rgb([30, 40, 50])).write_to(&mut image, ImageFormat::Png)?;
        let mut raw = image.into_inner();
        let mut chunk = b"tRNS".to_vec();
        chunk.extend([0, 30, 0, 40, 0, 50]);
        let crc = crc32fast::hash(&chunk).to_be_bytes();
        raw.splice(
            33..33,
            [6u32.to_be_bytes().to_vec(), chunk, crc.to_vec()].concat(),
        );
        assert_eq!(decode(&raw, "png")?.get_pixel(0, 0).0, [128; 3]);
        raw[47] ^= 1;
        assert!(decode(&raw, "png").is_err());
        Ok(())
    }

    #[test]
    fn hidden_rgb_removed_before_sampling_and_nonstatic_sources_are_rejected() -> Result<()> {
        let a = png([0, 0, 0])?;
        let b = png([255, 0, 255])?;
        let one = encode(&decode(&a, "png")?)?;
        let two = encode(&decode(&b, "png")?)?;
        assert_eq!(one.jpeg, two.jpeg);
        assert_eq!((one.width, one.height), (1280, 95));
        assert!(decode(&a, "jpg").is_err());
        assert!(decode(&one.jpeg, "png").is_err());
        assert!(decode(&one.jpeg, "heic").is_err());
        assert!(decode(b"GIF89a", "jpg").is_err());
        assert!(decode(b"Shell placeholder", "png").is_err());
        for chunk in [b"acTL", b"fdAT", b"fcTL", b"cICP"] {
            let mut other = a.clone();
            other.splice(33..33, [&[0u8; 4][..], chunk.as_slice(), &[0; 4]].concat());
            assert!(inspect_png(&other).is_err());
        }
        Ok(())
    }

    #[test]
    fn every_preview_rejects_truncation_metadata_and_payload_changes() -> Result<()> {
        let mut c = synthetic(0)?;
        assert!(synthetic(4).is_err());
        for marker in [0xe0, 0xe1, 0xe2, 0xed, 0xfe] {
            let mut tampered = c.jpeg.to_vec();
            tampered.splice(2..2, segment(marker, b"unexpected"));
            assert!(inspect_jpeg(&tampered, true).is_err());
        }
        assert!(inspect_jpeg(&c.jpeg[..c.jpeg.len() - 1], true).is_err());
        assert!(inspect_jpeg(&[c.jpeg.as_ref(), b"video"].concat(), true).is_err());
        c.width += 1;
        assert!(c.validate().is_err());
        c.width -= 1;
        c.sha.push('0');
        assert!(c.validate().is_err());
        Ok(())
    }
}
