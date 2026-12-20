//! Decode only the selected stream. No URL, filename, hardware manager,
//! browser player, timestamp synthesis or audio sample crosses this boundary.
use super::{track::Track, *};
use anyhow::{bail, Context};
use windows::{
    core::{Interface, GUID},
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED},
        UI::Shell::SHCreateMemStream,
    },
};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const END: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;
const FORMAT: u32 = MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32;

pub(super) const CODEC: &str = "解码器缺失或不支持该视频";
pub(super) const METADATA: &str = "视频颜色、方向或尺寸不一致";
pub(super) const TIMING: &str = "帧时间缺失、回退、重复或视频截断";

pub(super) fn decode(data: &[u8], track: &Track) -> Result<[Frame; 2]> {
    // This thread belongs solely to a one-shot subprocess. Primary COM
    // objects drop before Shutdown and no MF callback runs on this thread.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = api::Platform::start().and_then(|api| read(data, track, &api));
        CoUninitialize();
        result
    }
}

fn attr(ty: &IMFMediaType, key: &GUID) -> Result<Option<u32>> {
    match unsafe { ty.GetUINT32(key) } {
        Ok(n) => Ok(Some(n)),
        Err(e) if e.code() == MF_E_ATTRIBUTENOTFOUND => Ok(None),
        Err(e) => Err(e.into()),
    }
}

// AVC commonly stores 1080p in a 1088-line NV12 surface. Only strip
// right/bottom macroblock padding explicitly marked by a matching aperture.
fn surface(ty: &IMFMediaType, t: &Track, output: bool) -> Result<(usize, usize)> {
    let wh = unsafe { ty.GetUINT64(&MF_MT_FRAME_SIZE)? };
    let (w, h) = ((wh >> 32) as u32, wh as u32);
    let padded = (w, h) != (t.width, t.height);
    if padded {
        ensure!(
            output
                && dimensions(w, h)
                && w == t.width.next_multiple_of(16)
                && h == t.height.next_multiple_of(16),
            METADATA
        );
    }
    let mut confirmed = false;
    for key in [
        MF_MT_GEOMETRIC_APERTURE,
        MF_MT_MINIMUM_DISPLAY_APERTURE,
        MF_MT_PAN_SCAN_APERTURE,
    ] {
        let mut area = [0u8; 16];
        let mut used = 0;
        match unsafe { ty.GetBlob(&key, &mut area, Some(&mut used)) } {
            Ok(()) => {
                // MFVideoArea has two 16.16 origin values and a SIZE.
                ensure!(
                    used == 16
                        && area[..8] == [0; 8]
                        && area[8..12] == t.width.to_le_bytes()
                        && area[12..] == t.height.to_le_bytes(),
                    METADATA
                );
                confirmed |= key != MF_MT_PAN_SCAN_APERTURE;
            }
            Err(e) if e.code() == MF_E_ATTRIBUTENOTFOUND => (),
            Err(_) => bail!(METADATA),
        }
    }
    ensure!(!padded || confirmed, METADATA);
    Ok((w as usize, h as usize))
}
fn format(ty: &IMFMediaType, t: &Track, output: bool) -> Result<(usize, usize)> {
    let expected = if output {
        MFVideoFormat_NV12
    } else if t.hevc {
        MFVideoFormat_HEVC
    } else {
        MFVideoFormat_H264
    };
    unsafe {
        ensure!(
            ty.GetGUID(&MF_MT_MAJOR_TYPE)? == MFMediaType_Video
                && ty.GetGUID(&MF_MT_SUBTYPE)? == expected,
            CODEC
        );
    }
    // For HEVC require matching explicit color attributes on both
    // sides of the decoder. AVC must independently pass the SPS check.
    for (key, expected) in [
        // MF reports the rotation of the coded image. The display
        // matrix is the correction, hence the inverse angle.
        (MF_MT_VIDEO_ROTATION, (360 - i32::from(t.rotation)) % 360),
        (MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0),
        (MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
        (MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0),
        (
            MF_MT_VIDEO_NOMINAL_RANGE,
            if t.full {
                MFNominalRange_0_255.0
            } else {
                MFNominalRange_16_235.0
            },
        ),
    ] {
        match attr(ty, &key)? {
            None if key == MF_MT_VIDEO_ROTATION => (),
            None if !t.hevc => (),
            Some(n) if n == expected as u32 => (),
            _ => bail!(METADATA),
        }
    }
    surface(ty, t, output)
}

pub(super) fn pts(previous: Option<i64>, stamp: Option<i64>, duration: i64) -> Result<i64> {
    let v = stamp.context(TIMING)?;
    ensure!(
        (0..duration).contains(&v) && previous.map_or(v <= 2, |p| p < v),
        TIMING
    );
    Ok(v)
}

fn read(data: &[u8], track: &Track, api: &api::Platform) -> Result<[Frame; 2]> {
    // SHCreateMemStream copies exactly the supplied bytes. Going forwards
    // from the first sync sample avoids keyframe rounding and seek gaps.
    unsafe {
        let input = SHCreateMemStream(Some(data)).context(CODEC)?;
        let reader = api.source(&input).context(CODEC)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        format(&reader.GetNativeMediaType(VIDEO, 0)?, track, false)?;
        let ty = api.output_type()?;
        ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        ty.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader
            .SetCurrentMediaType(VIDEO, None, &ty)
            .context(CODEC)?;
        let mut nearest: [Option<(i64, IMFSample)>; 2] = [None, None];
        let mut last = None;
        let mut origin = 0;
        let mut storage = None;
        for i in 0..=track.times.len() {
            let (mut flags, mut stamp, mut current) = (0, i64::MIN, None);
            reader.ReadSample(
                VIDEO,
                0,
                None,
                Some(&mut flags),
                Some(&mut stamp),
                Some(&mut current),
            )?;
            ensure!(flags & !(FORMAT | END) == 0, TIMING);
            if i == 0 || flags & FORMAT != 0 {
                ensure!(i == 0, METADATA);
                storage = Some(format(&reader.GetCurrentMediaType(VIDEO)?, track, true)?);
            }
            if i == track.times.len() {
                ensure!(flags & END != 0 && current.is_none(), TIMING);
                break;
            }
            let sample = current.context(TIMING)?;
            let raw = sample.GetSampleTime().context(TIMING)?;
            ensure!(raw == stamp && flags & END == 0, TIMING);
            // Correct only the declared edit. Never infer an offset or
            // synthesize missing timestamps from nominal frame rates.
            if i == 0 && raw > 2 {
                ensure!(raw.abs_diff(track.offset) <= 2, TIMING);
                origin = raw;
            }
            let value = pts(last, raw.checked_sub(origin), track.duration)?;
            ensure!(value.abs_diff(track.times[i]) <= 2, TIMING);
            ensure!(
                sample.GetUINT32(&MFSampleExtension_Interlaced).unwrap_or(0) == 0,
                METADATA
            );
            last = Some(value);
            for (slot, num) in nearest.iter_mut().zip([1, 3]) {
                let distance = |p: i64| (p * 4 - track.duration * num).abs();
                if slot
                    .as_ref()
                    .is_none_or(|(prev, _)| distance(value) < distance(*prev))
                {
                    *slot = Some((value, sample.clone()));
                }
            }
        }
        let [Some(a), Some(b)] = nearest else {
            bail!(TIMING)
        };
        ensure!(a.0 < b.0, TIMING);
        let storage = storage.context(METADATA)?;
        Ok([frame(track, storage, a)?, frame(track, storage, b)?])
    }
}

fn nv12(sample: &IMFSample, length: usize) -> Result<Vec<u8>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        if let Ok(plane) = buffer.cast::<IMF2DBuffer>() {
            ensure!(plane.GetContiguousLength()? as usize == length, METADATA);
            let mut bytes = vec![0; length];
            plane.ContiguousCopyTo(&mut bytes)?;
            return Ok(bytes);
        }
        let mut ptr = std::ptr::null_mut();
        let mut used = 0;
        let mut max = 0;
        buffer.Lock(&mut ptr, Some(&mut max), Some(&mut used))?;
        // Copy while locked, for exactly the expected NV12 allocation.
        let bytes = (!ptr.is_null() && used <= max && used as usize == length)
            .then(|| std::slice::from_raw_parts(ptr, length).to_owned());
        buffer.Unlock()?;
        bytes.context(METADATA)
    }
}

// Invert BT.709 transfer and apply sRGB transfer once per 8-bit value.
// BT.709 and sRGB share primaries and white point.
fn gamma(v: u8) -> u8 {
    let value = f64::from(v) / 255.0;
    let linear = if value < 0.081 {
        value / 4.5
    } else {
        ((value + 0.099) / 1.099).powf(1.0 / 0.45)
    };
    let srgb = if linear <= 0.0031308 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round() as u8
}

fn frame(
    track: &Track,
    (stride, rows): (usize, usize),
    (pts_100ns, sample): (i64, IMFSample),
) -> Result<Frame> {
    let w = track.width as usize;
    let data = nv12(&sample, stride * rows * 3 / 2)?;
    let (luma, chroma) = data.split_at(stride * rows);
    let lut: [u8; 256] = std::array::from_fn(|i| gamma(i as u8));
    let channel = |v: f32| lut[v.round() as u8 as usize];
    let mut rgb = RgbImage::new(track.width, track.height);
    for (y, row) in rgb.as_mut().chunks_exact_mut(w * 3).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let uv = y / 2 * stride + (x & !1);
            let mut value = f32::from(luma[y * stride + x]);
            let mut u = f32::from(chroma[uv]) - 128.;
            let mut v = f32::from(chroma[uv + 1]) - 128.;
            if !track.full {
                value = (value - 16.) * (255. / 219.);
                u *= 255. / 224.;
                v *= 255. / 224.;
            }
            pixel.copy_from_slice(&[
                channel(value + 1.5748 * v),
                channel(value - 0.187324 * u - 0.468124 * v),
                channel(value + 1.8556 * u),
            ]);
        }
    }
    let pixels = match track.rotation {
        0 => rgb,
        90 => image::imageops::rotate270(&rgb),
        180 => image::imageops::rotate180(&rgb),
        270 => image::imageops::rotate90(&rgb),
        _ => bail!(METADATA),
    };
    Ok(Frame {
        pixels,
        pts_100ns,
        rotation: track.rotation,
    })
}
