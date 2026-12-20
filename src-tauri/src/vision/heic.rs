//! Conservative HEIC stills for paired MOV reviews. WIC only receives a
//! bounded in-memory image whose primary item and orientation are unambiguous.
//! Grids, auxiliary images, unknown colour metadata and tracks stay local.
use anyhow::{ensure, Context, Result};
use image::RgbImage;
mod sps;

const MAX_FILE: usize = 48 * 1024 * 1024;

fn uint(bytes: &[u8]) -> Result<usize> {
    Ok(u32::from_be_bytes(bytes.try_into()?) as usize)
}

// Only compact boxes. Reject implicit lengths and large offsets.
fn take<'a>(buf: &mut &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8]> {
    ensure!(buf.len() >= 8 && &buf[4..8] == kind, "HEIC 结构不受支持");
    let size = uint(&buf[..4])?;
    ensure!((8..=buf.len()).contains(&size), "HEIC 数据不完整");
    let body = &buf[8..size];
    *buf = &buf[size..];
    Ok(body)
}

struct Primary {
    size: (u32, u32),
    // EXIF transform applied exactly once, after WIC pixel decoding.
    orientation: u8,
    property: Option<usize>,
    exif: Option<usize>,
}

fn inspect(bytes: &[u8]) -> Result<Primary> {
    ensure!(bytes.len() <= MAX_FILE, "HEIC 文件超出预算");
    let mut root = bytes;
    let brand = take(&mut root, b"ftyp")?;
    ensure!(
        brand.starts_with(b"heic")
            && brand.len() >= 12
            && brand.len().is_multiple_of(4)
            && brand[8..]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|k| matches!(k, b"heic" | b"mif1" | b"miaf")),
        "HEIC 品牌未确认"
    );
    let mut meta = take(&mut root, b"meta")?
        .strip_prefix(&[0; 4])
        .context("未知 HEIC 版本")?;
    let data = take(&mut root, b"mdat")?;
    ensure!(root.is_empty(), "不支持带视频的 HEIC");
    let handler = take(&mut meta, b"hdlr")?;
    ensure!(handler.starts_with(b"\0\0\0\0\0\0\0\0pict"), "非静态图片");
    let loc = take(&mut meta, b"iloc")?;
    let info = take(&mut meta, b"iinf")?;
    let pitm = take(&mut meta, b"pitm")?;
    ensure!(pitm == [0, 0, 0, 0, 0, 1], "无法确认 HEIC 主图");
    let mut properties = take(&mut meta, b"iprp")?;
    let mut props = take(&mut properties, b"ipco")?;
    let associations = take(&mut properties, b"ipma")?;
    ensure!(properties.is_empty(), "HEIC 属性不明");

    // Accept exactly one coded image and at most one orientation-only
    // EXIF description. No external references or alternate extents.
    let with_exif = info.get(5) == Some(&2);
    let count = if with_exif { 2 } else { 1 };
    ensure!(
        info.starts_with(&[0, 0, 0, 0, 0, count]),
        "HEIC 图像数量不符"
    );
    let mut items = &info[6..];
    ensure!(
        take(&mut items, b"infe")? == b"\x02\0\0\0\0\x01\0\0hvc1\0",
        "非 HEVC 主图"
    );
    if with_exif {
        ensure!(
            take(&mut items, b"infe")? == b"\x02\0\0\x01\0\x02\0\0Exif\0"
                && take(&mut meta, b"iref")? == b"\0\0\0\0\0\0\0\x0ecdsc\0\x02\0\x01\0\x01",
            "HEIC 元数据关联不符"
        );
    }
    ensure!(
        items.is_empty() && meta.is_empty(),
        "附加图像或引用不受支持"
    );
    ensure!(
        loc.starts_with(&[0, 0, 0, 0, 0x44, 0x40, 0, count])
            && loc.len() == 8 + 18 * count as usize,
        "HEIC 位置不明"
    );
    let mut used = 0;
    for (index, item) in loc[8..].as_chunks::<18>().0.iter().enumerate() {
        ensure!(
            item[..4] == [0, index as u8 + 1, 0, 0]
                && item[8..14] == [0, 1, 0, 0, 0, 0]
                && uint(&item[4..8])? == bytes.len() - data.len() + used,
            "HEIC 项偏移无效"
        );
        let size = uint(&item[14..])?;
        ensure!(size > 0 && size <= data.len() - used, "HEIC 项越界");
        if index == 0 {
            let payload = &data[..size];
            ensure!(
                payload.len() > 6
                    && uint(&payload[..4])? == size - 4
                    && matches!(payload[4], 38 | 40)
                    && payload[5] == 1,
                "仅支持单个独立 HEVC 图像"
            );
        }
        used += size;
    }
    ensure!(used == data.len(), "HEIC 存在未声明的附件");
    let config = take(&mut props, b"hvcC")?;
    ensure!(
        config.len() > 23
            && config[0] == 1
            && config[16] & 3 == 1
            && config[17] & 7 == 0
            && config[18] & 7 == 0
            && config[21] & 3 == 3
            && config[22] == 3,
        "仅接受 8 位 HEVC 静图"
    );
    let mut sets = &config[23..];
    let mut coded = None;
    for nal in [32, 33, 34] {
        ensure!(
            sets.len() >= 7
                && sets[0] & 63 == nal
                && sets[1..3] == [0, 1]
                && sets[5] == nal << 1
                && sets[6] == 1,
            "HEVC 参数集无效"
        );
        let size = u16::from_be_bytes([sets[3], sets[4]]) as usize;
        ensure!(size >= 2 && size <= sets.len() - 5, "HEVC 参数越界");
        if nal == 33 {
            coded = Some(sps::check(&sets[7..size + 5])?);
        }
        sets = &sets[size + 5..];
    }
    ensure!(sets.is_empty(), "HEVC 附加数据不明");
    ensure!(
        take(&mut props, b"colr")? == b"nclx\0\x01\0\x0d\0\x01\x80",
        "仅接受全范围 sRGB SDR"
    );
    let spatial = take(&mut props, b"ispe")?;
    ensure!(
        spatial.len() == 12 && spatial[..4] == [0; 4],
        "HEIC 无效尺寸"
    );
    let w = uint(&spatial[4..8])? as u32;
    let h = uint(&spatial[8..])? as u32;
    ensure!(coded == Some((w, h)), "HEVC 与主图尺寸不符");
    ensure!(
        w.min(h) > 0 && w.max(h) <= 16384 && u64::from(w) * u64::from(h) <= 32_000_000,
        "HEIC 尺寸超限"
    );
    ensure!(
        take(&mut props, b"pixi")? == [0, 0, 0, 0, 3, 8, 8, 8],
        "非 8 位三通道 HEIC"
    );

    // HEIF irot is counterclockwise. Accept a single transform, and
    // require agreement with EXIF when present. Never rotate twice.
    let property =
        (!props.is_empty()).then(|| props.as_ptr() as usize - bytes.as_ptr() as usize + 4);
    let orientation = match props {
        [] => 1,
        b"\0\0\0\x09irot\x01" => 8,
        b"\0\0\0\x09irot\x02" => 3,
        b"\0\0\0\x09irot\x03" => 6,
        b"\0\0\0\x09imir\x00" => 4,
        b"\0\0\0\x09imir\x01" => 2,
        _ => anyhow::bail!("HEIC 方向不明"),
    };
    let expected: &[u8] = if property.is_some() {
        &[5, 129, 2, 3, 4, 133]
    } else {
        &[4, 129, 2, 3, 4]
    };
    ensure!(
        associations.starts_with(&[0, 0, 0, 0, 0, 0, 0, 1, 0, 1])
            && &associations[10..] == expected,
        "HEIC 主图属性未核验"
    );
    let exif = if with_exif {
        ensure!(uint(&loc[40..44])? == 36, "HEIC EXIF 不受支持");
        let start = bytes.len() - 36;
        let tags = &bytes[start..];
        ensure!(
            &tags[..29] == b"\0\0\0\x06Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0"
                && tags[29] == orientation
                && tags[30..] == [0; 6],
            "HEIC 与 EXIF 方向冲突"
        );
        Some(start + 29)
    } else {
        None
    };
    Ok(Primary {
        size: (w, h),
        orientation,
        property,
        exif,
    })
}

pub(crate) fn decode(bytes: &[u8]) -> Result<RgbImage> {
    let main = inspect(bytes)?;
    // WIC versions can interpret orientation differently. Neutralize both
    // orientation encodings in a private copy before decoding the pixels.
    let mut owned = bytes.to_vec();
    if let Some(offset) = main.property {
        owned[offset..offset + 5].copy_from_slice(b"irot\0");
    }
    if let Some(offset) = main.exif {
        owned[offset] = 1;
    }
    let rgb = wic(&owned, main.size)?;
    use image::imageops;
    Ok(match main.orientation {
        1 => rgb,
        2 => imageops::flip_horizontal(&rgb),
        3 => imageops::rotate180(&rgb),
        4 => imageops::flip_vertical(&rgb),
        6 => imageops::rotate90(&rgb),
        8 => imageops::rotate270(&rgb),
        _ => anyhow::bail!("未知方向"),
    })
}

#[cfg(not(windows))]
fn wic(_: &[u8], _: (u32, u32)) -> Result<RgbImage> {
    anyhow::bail!("缺少 HEIC 解码器")
}

#[cfg(windows)]
fn wic(bytes: &[u8], size: (u32, u32)) -> Result<RgbImage> {
    use windows::Win32::{Graphics::Imaging::*, System::Com::*};
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    // The memory stream borrows bytes for this synchronous decode. Its
    // COM references drop before the enclosing slice and COM apartment.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _com = Com;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder: IWICBitmapDecoder =
            CoCreateInstance(&CLSID_WICHeifDecoder, None, CLSCTX_INPROC_SERVER)?;
        decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand)?;
        ensure!(
            decoder.GetContainerFormat()? == GUID_ContainerFormatHeif
                && decoder.GetFrameCount()? == 1,
            "HEIC 主图不明"
        );
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        ensure!((w, h) == size, "HEIC 主图尺寸不符");
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat24bppRGB,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut rgb = RgbImage::new(w, h);
        converter.CopyPixels(std::ptr::null(), 3 * w, rgb.as_mut())?;
        Ok(rgb)
    }
}

#[cfg(test)]
mod tests;
