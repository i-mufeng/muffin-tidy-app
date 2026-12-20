//! Offline DINOv2 input. Decode only bytes from the same verified open file.
#[cfg(test)]
use super::verified;
use anyhow::{ensure, Context, Result};
use image::{
    imageops::{self, FilterType},
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage,
};
use moxcms::{ColorProfile, Layout, TransformOptions};
use std::{
    fs::File,
    io::{BufReader, Seek},
    path::Path,
};
pub const POLICY: &str = "dinov2-rgb224-v1:exif-moxcms081-srgb-midgray-image02510-catmull";
pub const FLOATS: usize = 3 * 224 * 224;

pub struct Original(File);
impl Original {
    #[cfg(test)]
    pub fn open(path: &Path, sha: &str) -> Result<Self> {
        Ok(Self(verified(path, sha, 512 * 1024 * 1024)?))
    }
    pub fn open_live(path: &Path, sha: &str, live: &impl Fn() -> bool) -> Result<Self> {
        Ok(Self(super::verified_live(
            path,
            sha,
            512 * 1024 * 1024,
            live,
        )?))
    }
    pub fn tensor(&mut self) -> Result<Vec<f32>> {
        self.0.rewind()?;
        let reader = ImageReader::new(BufReader::new(&self.0)).with_guessed_format()?;
        ensure!(
            matches!(
                reader.format(),
                Some(
                    ImageFormat::Jpeg
                        | ImageFormat::Png
                        | ImageFormat::WebP
                        | ImageFormat::Tiff
                        | ImageFormat::Bmp
                )
            ),
            "模型不支持此原片格式"
        );
        let mut limits = Limits::default();
        limits.max_image_width = Some(24576);
        limits.max_image_height = Some(24576);
        limits.max_alloc = Some(256 * 1024 * 1024);
        let mut reader = reader;
        reader.limits(limits);
        let mut decoder = reader.into_decoder()?;
        let (w, h) = decoder.dimensions();
        ensure!(
            decoder.total_bytes() <= 256 * 1024 * 1024 && u64::from(w) * u64::from(h) <= 50_000_000,
            "图像超出解码预算"
        );
        let size = output_size(w, h)?;
        let orientation = decoder.orientation()?;
        let icc = decoder.icc_profile()?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(orientation);
        let mut rgb = srgb(image, icc.as_deref())?;
        if rgb.width() != w {
            rgb = imageops::resize(&rgb, size.1, size.0, FilterType::CatmullRom);
        } else {
            rgb = imageops::resize(&rgb, size.0, size.1, FilterType::CatmullRom);
        }
        Ok(normalize(&rgb))
    }
}

fn output_size(w: u32, h: u32) -> Result<(u32, u32)> {
    let short = w.min(h);
    ensure!(
        short > 0 && w.max(h) <= short.saturating_mul(32) && w.max(h) <= 24576,
        "图像尺寸或比例不适用"
    );
    Ok((w * 256 / short, h * 256 / short))
}

pub(super) fn srgb(img: DynamicImage, icc: Option<&[u8]>) -> Result<RgbImage> {
    if !img.color().has_alpha() && icc.is_none() {
        return Ok(img.into_rgb8());
    }
    let mut rgba = img.into_rgba8();
    if let Some(bytes) = icc {
        ensure!(bytes.len() <= 4 * 1024 * 1024, "颜色配置过大");
        let profile = ColorProfile::new_from_slice(bytes).context("不能读取颜色配置")?;
        let convert = profile.create_transform_8bit(
            Layout::Rgba,
            &ColorProfile::new_srgb(),
            Layout::Rgba,
            TransformOptions::default(),
        )?;
        let stride = rgba.width() as usize * 4;
        let mut line = vec![0; stride];
        for row in rgba.chunks_exact_mut(stride) {
            convert.transform(row, &mut line)?;
            for (pixel, dst) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(line.as_chunks::<4>().0)
            {
                pixel[..3].copy_from_slice(&dst[..3]);
            }
        }
    }
    Ok(RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let a = u32::from(a);
        image::Rgb([r, g, b].map(|c| ((u32::from(c) * a + 128 * (255 - a) + 127) / 255) as u8))
    }))
}

fn normalize(rgb: &RgbImage) -> Vec<f32> {
    let start_x = (rgb.width() - 224) / 2;
    let start_y = (rgb.height() - 224) / 2;
    let mut v = vec![0.; FLOATS];
    for y in 0..224 {
        for x in 0..224 {
            let pixel = rgb.get_pixel(x + start_x, y + start_y);
            for c in 0..3 {
                v[c * 224 * 224 + (224 * y + x) as usize] = (f32::from(pixel[c]) / 255.0
                    - [0.485, 0.456, 0.406][c])
                    / [0.229, 0.224, 0.225][c];
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn rgb_chw_alpha_orientation_and_size() -> Result<()> {
        assert_eq!(output_size(300, 200)?, (384, 256));
        assert!(output_size(1, 65535).is_err());
        assert!(output_size(0, 0).is_err());
        assert!(output_size(45000, 45000).is_err());
        let mut rgb = RgbImage::from_fn(256, 256, |x, _| {
            if x < 128 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        });
        let a = normalize(&rgb);
        assert_eq!(a.len(), FLOATS);
        assert!((a[0] - 0.515 / 0.229).abs() < 1e-5 && a[224 * 224] < 0.);
        imageops::rotate180_in_place(&mut rgb);
        assert!(normalize(&rgb)[0] < 0.);
        let transparent = image::RgbaImage::from_pixel(3, 3, image::Rgba([23, 255, 90, 0]));
        assert_eq!(srgb(transparent.into(), None)?.get_pixel(0, 0).0, [128; 3]);
        let d = tempfile::tempdir()?;
        let path = d.path().join("test.png");
        rgb.save(&path)?;
        let bytes = std::fs::read(&path)?;
        let sha = hex::encode(Sha256::digest(&bytes));
        let stat = path.metadata()?.modified()?;
        assert_eq!(Original::open(&path, &sha)?.tensor()?, normalize(&rgb));
        let mut other = bytes;
        other[17] ^= 1;
        std::fs::write(&path, other)?;
        File::options()
            .write(true)
            .open(&path)?
            .set_modified(stat)?;
        assert!(Original::open(&path, &sha).is_err());
        Ok(())
    }
}
