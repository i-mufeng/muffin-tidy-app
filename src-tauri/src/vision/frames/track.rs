//! Narrow ISO BMFF admission policy. Read the video track independently
//! of the codec so a longer audio track cannot shift the target instants.
use super::*;
use anyhow::{bail, Context};

pub(super) struct Track {
    pub width: u32,
    pub height: u32,
    pub rotation: u16,
    pub duration: i64,
    pub offset: i64,
    pub times: Vec<i64>,
    pub hevc: bool,
    pub full: bool,
}

fn field<const N: usize>(data: &[u8], offset: usize) -> Result<[u8; N]> {
    Ok(data
        .get(offset..offset + N)
        .context(FrameError("视频容器截断"))?
        .try_into()?)
}
fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(field(data, offset)?))
}

struct Boxes<'a>(Vec<([u8; 4], &'a [u8])>);
impl<'a> Boxes<'a> {
    fn parse(mut data: &'a [u8]) -> Result<Self> {
        let mut list = vec![];
        while !data.is_empty() {
            ensure!(list.len() < 4096, FrameError("视频容器过于复杂"));
            let kind = field(data, 4)?;
            let (size, head) = match u32_at(data, 0)? {
                0 => (data.len(), 8),
                1 => (usize::try_from(u64::from_be_bytes(field(data, 8)?))?, 16),
                n => (n as usize, 8),
            };
            let body = data
                .get(head..size)
                .context(FrameError("视频容器超出边界"))?;
            list.push((kind, body));
            data = &data[size..];
        }
        Ok(Self(list))
    }
    fn optional(&self, kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
        let mut entries = self.0.iter().filter(|(name, _)| name == kind);
        let first = entries.next().map(|e| e.1);
        ensure!(entries.next().is_none(), FrameError("视频轨信息重复"));
        Ok(first)
    }
    fn get(&self, kind: &[u8; 4]) -> Result<&'a [u8]> {
        self.optional(kind)?
            .context(FrameError("视频容器缺少必要信息"))
    }
    fn child(&self, kind: &[u8; 4]) -> Result<Self> {
        Self::parse(self.get(kind)?)
    }
}

// Permit only a rigid quarter-turn. tkhd uses 16.16 for scale and
// translation, and 2.30 for the final homogeneous column.
fn rotation(header: &[u8], offset: usize) -> Result<u16> {
    let mut m = [0; 9];
    for (i, v) in m.iter_mut().enumerate() {
        *v = i32::from_be_bytes(field(header, offset + i * 4)?);
    }
    const U: i32 = 65536;
    const N: i32 = -U;
    const W: i32 = 1 << 30;
    match m {
        [U, 0, 0, 0, U, 0, _, _, W] => Ok(0),
        [0, N, 0, U, 0, 0, _, _, W] => Ok(90),
        [N, 0, 0, 0, N, 0, _, _, W] => Ok(180),
        [0, U, 0, N, 0, 0, _, _, W] => Ok(270),
        _ => bail!(FrameError("视频旋转、镜像或缩放矩阵无法核对")),
    }
}
fn version(header: &[u8]) -> Result<bool> {
    match header.first() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => bail!(FrameError("视频容器版本无法核对")),
    }
}

fn timing(table: &[u8], header: &[u8]) -> Result<(Vec<i64>, i64)> {
    let (scale, duration) = if version(header)? {
        (u32_at(header, 20)?, u64::from_be_bytes(field(header, 24)?))
    } else {
        (u32_at(header, 12)?, u64::from(u32_at(header, 16)?))
    };
    let scale = u64::from(scale);
    ensure!(
        scale > 0 && duration > 0 && duration <= scale * 10,
        FrameError("视频时长无效或超过 10 秒")
    );
    let entries = u32_at(table, 4)? as usize;
    ensure!(
        entries <= MAX_SAMPLES && table.len() == 8 + entries * 8,
        FrameError("视频时间表无效或超过 300 帧")
    );
    let mut dts = Vec::new();
    let mut ticks = 0;
    for pair in table[8..].as_chunks::<8>().0 {
        let n = u32_at(pair, 0)? as usize;
        let delta = u32_at(pair, 4)?;
        ensure!(
            n > 0 && n <= MAX_SAMPLES - dts.len() && delta > 0,
            FrameError("视频时间重复或超过 300 帧")
        );
        for _ in 0..n {
            dts.push(ticks as i64);
            ticks += u64::from(delta);
        }
    }
    ensure!(
        dts.len() >= 2 && ticks == duration,
        FrameError("视频帧不足或时长冲突")
    );
    let span = (ticks * SECOND as u64 / scale) as i64;
    ensure!(span >= 2, FrameError("视频时长过短"));
    Ok((dts, span))
}

// Media Foundation may expose positive composition timestamps before
// applying an MP4 edit (typical for B-frames). Allow one normal-speed
// edit spanning the entire video. Reject trims and discontinuities.
fn edit(track: &Boxes<'_>, movie: &[u8], media: &[u8], span: i64) -> Result<i64> {
    let Some(edts) = track.optional(b"edts")? else {
        return Ok(0);
    };
    let edits = Boxes::parse(edts)?.get(b"elst")?;
    ensure!(u32_at(edits, 4)? == 1, FrameError("视频存在多个时间范围"));
    let (length, offset, rate) = if version(edits)? {
        (
            u64::from_be_bytes(field(edits, 8)?),
            i64::from_be_bytes(field(edits, 16)?),
            24,
        )
    } else {
        (
            u64::from(u32_at(edits, 8)?),
            i64::from(i32::from_be_bytes(field(edits, 12)?)),
            16,
        )
    };
    ensure!(
        offset >= 0 && u32_at(edits, rate)? == 65536,
        FrameError("视频含空白或变速编辑")
    );
    let movie_hz = i64::from(u32_at(movie, if version(movie)? { 20 } else { 12 })?);
    let media_hz = i64::from(u32_at(media, if version(media)? { 20 } else { 12 })?);
    ensure!(
        movie_hz > 0 && media_hz > 0 && offset <= 10 * media_hz,
        FrameError("视频时间单位异常")
    );
    let ticks = i128::from(length) * i128::from(SECOND);
    let timeline = i128::from(span) * i128::from(movie_hz);
    ensure!(
        (ticks - timeline).abs() <= i128::from(SECOND + movie_hz),
        FrameError("视频时长与编辑表不一致")
    );
    Ok(offset)
}

// stts is in decode order. Apply ctts, sort by presentation and verify
// that the declared edit excludes no leading or trailing frame. These
// values validate decoded PTS, they are never used as a substitute.
fn composition(
    times: &mut [i64],
    ctts: Option<&[u8]>,
    offset: i64,
    hz: i64,
    duration: i64,
) -> Result<()> {
    if let Some(c) = ctts {
        let signed = version(c)?;
        let entries = u32_at(c, 4)? as usize;
        ensure!(
            entries <= times.len() && c.len() == 8 + 8 * entries,
            FrameError("视频显示时间表长度错误")
        );
        let mut i = 0;
        for group in c[8..].as_chunks::<8>().0 {
            let n = u32_at(group, 0)? as usize;
            ensure!(
                n > 0 && n <= times.len() - i,
                FrameError("视频显示帧数错误")
            );
            let delta = if signed {
                i64::from(i32::from_be_bytes(field(group, 4)?))
            } else {
                i64::from(u32_at(group, 4)?)
            };
            for time in &mut times[i..i + n] {
                *time += delta;
            }
            i += n;
        }
        ensure!(i == times.len(), FrameError("缺少视频显示时间"));
        times.sort_unstable();
    }
    ensure!(
        times.first() == Some(&offset),
        FrameError("视频编辑起点与显示时间不一致")
    );
    for time in times.iter_mut() {
        *time = (*time - offset) * SECOND / hz;
        ensure!(
            (0..duration).contains(time),
            FrameError("视频画面超出编辑范围")
        );
    }
    ensure!(
        times.windows(2).all(|w| w[0] < w[1]),
        FrameError("视频显示时间重复")
    );
    Ok(())
}

fn color(data: &[u8]) -> Result<bool> {
    ensure!(
        data.get(4..10) == Some(&[0, 1, 0, 1, 0, 1]),
        FrameError("仅支持可验证的 BT.709 SDR 视频")
    );
    match data {
        [b'n', b'c', b'l', b'c', ..] if data.len() == 10 => Ok(false),
        [b'n', b'c', b'l', b'x', ..] if data.len() == 11 && data[10] & 127 == 0 => {
            Ok(data[10] == 128)
        }
        _ => bail!(FrameError("视频颜色范围不明")),
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Track> {
    let root = Boxes::parse(bytes)?;
    ensure!(
        root.get(b"ftyp")?.len() >= 8
            && !root.get(b"mdat")?.is_empty()
            && root.optional(b"moof")?.is_none(),
        FrameError("缺少视频数据或视频已分片")
    );
    let movie = root.child(b"moov")?;
    let mvhd = movie.get(b"mvhd")?;
    ensure!(
        rotation(mvhd, if version(mvhd)? { 48 } else { 36 })? == 0,
        FrameError("不支持容器级旋转")
    );
    let mut video = None;
    for (_, body) in movie.0.iter().filter(|(name, _)| name == b"trak") {
        let track = Boxes::parse(body)?;
        let media = track.child(b"mdia")?;
        if field::<4>(media.get(b"hdlr")?, 8)? != *b"vide" {
            continue;
        }
        ensure!(video.is_none(), FrameError("存在多个视频轨"));
        let h = track.get(b"tkhd")?;
        let rotation = rotation(h, if version(h)? { 52 } else { 40 })?;
        let minf = media.child(b"minf")?;
        // Only a self-contained data reference can refer to this byte range.
        let dref = minf.child(b"dinf")?.get(b"dref")?;
        ensure!(
            u32_at(dref, 4)? == 1
                && u32_at(dref, 16)? == 1
                && matches!(&field::<4>(dref, 12)?, b"url " | b"alis"),
            FrameError("视频包含外部引用")
        );
        let table = minf.child(b"stbl")?;
        let mdhd = media.get(b"mdhd")?;
        let (mut times, duration) = timing(table.get(b"stts")?, mdhd)?;
        let offset = edit(&track, mvhd, mdhd, duration)?;
        let hz = i64::from(u32_at(mdhd, if version(mdhd)? { 20 } else { 12 })?);
        composition(&mut times, table.optional(b"ctts")?, offset, hz, duration)?;
        let offset = offset * SECOND / hz;
        ensure!(
            u32_at(table.get(b"stsz")?, 8)? as usize == times.len(),
            FrameError("视频样本数不一致")
        );
        let stsd = table.get(b"stsd")?;
        ensure!(u32_at(stsd, 4)? == 1, FrameError("视频格式不唯一"));
        let entries = Boxes::parse(&stsd[8..])?;
        ensure!(entries.0.len() == 1, FrameError("视频描述不唯一"));
        let (kind, entry) = entries.0[0];
        let hevc = match &kind {
            b"avc1" => false,
            b"hvc1" => true,
            _ => bail!(FrameError("仅支持 H.264 和 HEVC 视频")),
        };
        let width = u32::from(u16::from_be_bytes(field(entry, 24)?));
        let height = u32::from(u16::from_be_bytes(field(entry, 26)?));
        ensure!(
            dimensions(width, height),
            FrameError("视频尺寸超限或不是偶数")
        );
        ensure!(
            field::<2>(entry, 6)? == [0, 1],
            FrameError("视频引用不匹配")
        );
        let extras = Boxes::parse(entry.get(78..).context(FrameError("视频描述不完整"))?)?;
        for key in [b"clap", b"dvcC", b"dvvC", b"mdcv", b"clli", b"amve"] {
            ensure!(
                extras.optional(key)?.is_none(),
                FrameError("视频裁切或 HDR 无法核对")
            );
        }
        if let Some(pasp) = extras.optional(b"pasp")? {
            ensure!(
                u32_at(pasp, 0)? > 0 && u32_at(pasp, 0)? == u32_at(pasp, 4)?,
                FrameError("非方形视频像素")
            );
        }
        if hevc {
            let config = extras.get(b"hvcC")?;
            ensure!(
                config.len() >= 23 && config[17] & 7 == 0 && config[18] & 7 == 0,
                FrameError("未验证高位深 HEVC 视频")
            );
        }
        let full = color(
            extras
                .optional(b"colr")?
                .context(FrameError("视频缺少色彩标记"))?,
        )?;
        if !hevc {
            avc::validate(extras.get(b"avcC")?, width, height, full)?;
        }
        video = Some(Track {
            width,
            height,
            rotation,
            duration,
            offset,
            times,
            hevc,
            full,
        });
    }
    video.context(FrameError("无有效视频轨"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_time(n: u32, delta: u32, scale: u32) -> Result<(usize, i64)> {
        let mut media = vec![0; 12];
        media.extend(scale.to_be_bytes());
        media.extend(n.saturating_mul(delta).to_be_bytes());
        let times = [0, 1, n, delta]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>();
        timing(&times, &media).map(|(ts, span)| (ts.len(), span))
    }
    #[test]
    fn time_and_decode_caps_are_independent() {
        assert_eq!(sample_time(300, 1, 30).unwrap(), (300, 10 * SECOND));
        assert_eq!(sample_time(2, 1, 10).unwrap(), (2, SECOND / 5));
        for params in [
            (1, 1, 1),
            (301, 1, 120),
            (300, 1, 29),
            (2, 0, 1),
            (2, 1, 0),
            (300, u32::MAX, u32::MAX),
        ] {
            assert!(sample_time(params.0, params.1, params.2).is_err());
        }
    }
    #[test]
    fn checked_composition_never_includes_trimmed_content() {
        let mut times = vec![0, 2048, 4096];
        assert!(composition(&mut times, None, 20000, 16384, 2 * SECOND).is_err());
        let ctts = [0u32, 3, 1, 2048, 1, 4096, 1, 0]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>();
        composition(&mut times, Some(&ctts), 2048, 16384, 2 * SECOND).unwrap();
        assert_eq!(times, [0, 1_250_000, 2_500_000]);
    }
    #[test]
    fn unknown_transforms_hdr_and_truncation_are_local_only() {
        let matrix = [-65536_i32, 0, 0, 0, 65536, 0, 0, 0, 1 << 30]
            .into_iter()
            .flat_map(i32::to_be_bytes)
            .collect::<Vec<_>>();
        assert!(rotation(&matrix, 0).is_err());
        for (tag, ok) in [(1, true), (2, false), (16, false), (18, false)] {
            assert_eq!(
                color(&[b'n', b'c', b'l', b'x', 0, 1, 0, tag, 0, 1, 0]).is_ok(),
                ok
            );
        }
        for len in [1u32, 2, 7, 9, u32::MAX] {
            assert!(Boxes::parse(&[len.to_be_bytes(), *b"moov"].concat()).is_err());
        }
    }
}
