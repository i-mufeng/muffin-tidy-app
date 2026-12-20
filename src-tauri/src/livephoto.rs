use quick_xml::{events::Event, Reader};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// Apple iOS MakerNote 是独立的大端 IFD。其值偏移相对于 MakerNote 而不是外层 TIFF。
pub fn apple_identifier(note: &[u8]) -> Option<&str> {
    let body = note.strip_prefix(b"Apple iOS\0\0\x01MM")?;
    let count = usize::from(u16::from_be_bytes(body.get(..2)?.try_into().ok()?));
    let entries = body.get(2..2 + count * 12)?;
    let mut found = None;
    for entry in entries.as_chunks::<12>().0 {
        if entry[..4] != [0, 17, 0, 2] {
            continue;
        } // AssetIdentifier, ASCII
        let size = u32::from_be_bytes(entry[4..8].try_into().ok()?) as usize;
        let offset = u32::from_be_bytes(entry[8..12].try_into().ok()?) as usize;
        if !(5..=257).contains(&size) || offset < 16 + count * 12 || found.is_some() {
            return None;
        }
        let data = note.get(offset..offset.checked_add(size)?)?;
        let id = std::str::from_utf8(data)
            .ok()?
            .trim_end_matches('\0')
            .trim();
        if id.is_empty() || id.len() > 256 || !id.is_ascii() || id.chars().any(char::is_control) {
            return None;
        }
        found = Some(id);
    }
    found
}

#[derive(Default)]
struct Xmp {
    motion: bool,
    legacy_offset: Option<u64>,
    directory_length: Option<u64>,
    identifier: Option<String>,
}

fn parse_xmp(xml: &str) -> Option<Xmp> {
    let mut reader = Reader::from_str(xml);
    let mut xmp = Xmp::default();
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) | Event::Empty(tag) => {
                let mut mp4 = false;
                let mut video_item = false;
                let mut length = None;
                for attr in tag.attributes() {
                    let attr = attr.ok()?;
                    let value = attr.value.trim();
                    match attr.key.as_ref() {
                        "Camera:MotionPhoto"
                        | "GCamera:MotionPhoto"
                        | "GCamera:MicroVideo"
                        | "Camera:MicroVideo"
                        | "MicroVideo:MicroVideo" => {
                            xmp.motion |= value == "1";
                        }
                        "GCamera:MicroVideoOffset"
                        | "Camera:MicroVideoOffset"
                        | "MicroVideo:MicroVideoOffset" => xmp.legacy_offset = value.parse().ok(),
                        "apple-fi:Identifier" if !value.is_empty() && value.len() <= 256 => {
                            xmp.identifier = Some(value.to_owned());
                        }
                        "Item:Mime" => mp4 = value == "video/mp4",
                        "Item:Semantic" => video_item = value == "MotionPhoto",
                        "Item:Length" => length = value.parse().ok(),
                        _ => {}
                    }
                }
                if mp4 && video_item {
                    xmp.directory_length = length;
                }
            }
            Event::Eof => return Some(xmp),
            _ => {}
        }
    }
}

// XMP 标记可在转存时残留。只有范围有效且确实以 MP4 文件头开始时才提供播放。
fn verified_offset(file: &mut File, xmp: &Xmp) -> std::io::Result<Option<u64>> {
    if !xmp.motion {
        return Ok(None);
    }
    let end = file.metadata()?.len();
    let header_end = file.stream_position()?;
    for len in [xmp.directory_length, xmp.legacy_offset]
        .into_iter()
        .flatten()
    {
        let Some(start) = end.checked_sub(len) else {
            continue;
        };
        if len < 16 || start <= header_end {
            continue;
        }
        file.seek(SeekFrom::Start(start))?;
        let mut header = [0u8; 8];
        file.read_exact(&mut header)?;
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as u64;
        if &header[4..] == b"ftyp" && (16..=len).contains(&size) {
            return Ok(Some(len));
        }
    }
    Ok(None)
}

fn jpeg_xmp(file: &mut File) -> std::io::Result<Option<Xmp>> {
    file.rewind()?;
    Ok(read_jpeg_xmp_from(file)?.and_then(|xml| parse_xmp(&xml)))
}

pub fn read_xmp_data(file: &mut File) -> std::io::Result<(bool, Option<String>)> {
    let Some(xmp) = jpeg_xmp(file)? else {
        return Ok((false, None));
    };
    Ok((verified_offset(file, &xmp)?.is_some(), xmp.identifier))
}

pub fn motion_photo_offset_in(file: &mut File) -> Option<u64> {
    let xmp = jpeg_xmp(file).ok()??;
    verified_offset(file, &xmp).ok()?
}

// 不完整 JPEG 段按无 XMP 处理，其他 I/O 错误必须告知调用方。
fn read_complete(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<bool> {
    match reader.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// JPEG 段有明确长度；仅读取头部，绝不进入 SOS 后的压缩图像或尾部视频。
/// 512 KiB 是畸形/超长头部的总预算，不再是每张照片固定的读取量。
fn read_jpeg_xmp_from(reader: impl Read) -> std::io::Result<Option<String>> {
    const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    let mut reader = reader.take(512 * 1024);
    let mut pair = [0u8; 2];
    if !read_complete(&mut reader, &mut pair)? || pair != [0xff, 0xd8] {
        return Ok(None);
    }
    loop {
        if !read_complete(&mut reader, &mut pair)? || pair[0] != 0xff {
            return Ok(None);
        }
        // JPEG permits repeated 0xff fill bytes preceding a marker.
        while pair[1] == 0xff {
            if !read_complete(&mut reader, &mut pair[1..])? {
                return Ok(None);
            }
        }
        match pair[1] {
            0xda | 0xd9 => return Ok(None), // SOS / EOI
            0x01 | 0xd0..=0xd7 => continue, // standalone markers
            0x00 | 0xd8 => return Ok(None), // invalid outside entropy data
            _ => {}
        }
        let marker = pair[1];
        if !read_complete(&mut reader, &mut pair)? {
            return Ok(None);
        }
        let length = u16::from_be_bytes(pair) as usize;
        if length < 2 {
            return Ok(None);
        }
        let payload_len = length - 2;
        if payload_len as u64 > reader.limit() {
            return Ok(None);
        }
        if marker == 0xe1 {
            let mut payload = vec![0; payload_len];
            if !read_complete(&mut reader, &mut payload)? {
                return Ok(None);
            }
            if payload.starts_with(XMP_HEADER) {
                return Ok(Some(
                    String::from_utf8_lossy(&payload[XMP_HEADER.len()..]).into_owned(),
                ));
            }
        } else {
            let copied = std::io::copy(
                &mut reader.by_ref().take(payload_len as u64),
                &mut std::io::sink(),
            )?;
            if copied != payload_len as u64 {
                return Ok(None);
            }
        }
    }
}

// nom-exif 3.8 把 mvhd、tkhd 的 v1 字段按 v0 宽度解析。这里按父容器边界
// 单独读取需要的字段，所有 atom 共享一次扫描预算，禁止读取 mdat 载荷。
#[derive(Default, Debug)]
pub struct QuickTimeDetails {
    pub duration: Option<f64>,
    pub creation_unix: Option<i64>,
    pub identifier: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
}

type Bounds = std::ops::Range<u64>;
struct Atom {
    kind: [u8; 4],
    body: Bounds,
}

struct Movie<'a> {
    file: &'a mut File,
    remaining: usize,
}

impl Movie<'_> {
    fn prefix<const N: usize>(&mut self, bounds: &Bounds) -> std::io::Result<Option<[u8; N]>> {
        if bounds.end.saturating_sub(bounds.start) < N as u64 {
            return Ok(None);
        }
        self.file.seek(SeekFrom::Start(bounds.start))?;
        let mut bytes = [0; N];
        self.file.read_exact(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn next(&mut self, bounds: &mut Bounds) -> std::io::Result<Option<Atom>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        let Some(header) = self.prefix::<8>(bounds)? else {
            return Ok(None);
        };
        let short = u32::from_be_bytes(header[..4].try_into().unwrap());
        let size = match short {
            0 => bounds.end - bounds.start,
            1 => {
                let Some(large) = self.prefix::<8>(&(bounds.start + 8..bounds.end))? else {
                    return Ok(None);
                };
                u64::from_be_bytes(large)
            }
            n => u64::from(n),
        };
        let prefix = if short == 1 { 16 } else { 8 };
        if size < prefix || size > bounds.end - bounds.start {
            return Ok(None);
        }
        let body = bounds.start + prefix..bounds.start + size;
        bounds.start = body.end;
        Ok(Some(Atom {
            kind: header[4..].try_into().unwrap(),
            body,
        }))
    }

    fn find(&mut self, mut bounds: Bounds, name: &[u8; 4]) -> std::io::Result<Option<Bounds>> {
        while let Some(atom) = self.next(&mut bounds)? {
            if &atom.kind == name {
                return Ok(Some(atom.body));
            }
        }
        Ok(None)
    }

    fn video_track(&mut self, track: Bounds) -> std::io::Result<bool> {
        let Some(mdia) = self.find(track.clone(), b"mdia")? else {
            return Ok(false);
        };
        let Some(hdlr) = self.find(mdia, b"hdlr")? else {
            return Ok(false);
        };
        if !self
            .prefix::<12>(&hdlr)?
            .is_some_and(|h| &h[8..] == b"vide")
        {
            return Ok(false);
        }
        let Some(tkhd) = self.find(track, b"tkhd")? else {
            return Ok(false);
        };
        // 宽、高为 16.16 定点数，两个 64 位时间和 64 位时长使 v1 的偏移增加 12。
        let Some([version]) = self.prefix::<1>(&tkhd)? else {
            return Ok(false);
        };
        let offset = match version {
            0 => 76,
            1 => 88,
            _ => return Ok(false),
        };
        let dims = tkhd.start.saturating_add(offset)..tkhd.end;
        Ok(self
            .prefix::<8>(&dims)?
            .is_some_and(|v| v[0..2] != [0, 0] && v[4..6] != [0, 0]))
    }

    fn movie_header(&mut self, bounds: Bounds, info: &mut QuickTimeDetails) -> std::io::Result<()> {
        let Some(bytes) = self.prefix::<32>(&bounds)? else {
            return Ok(());
        };
        let size = bounds.end - bounds.start;
        let u32_at = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
        let u64_at = |i: usize| u64::from_be_bytes(bytes[i..i + 8].try_into().unwrap());
        let (created, scale, duration, missing) = match bytes[0] {
            0 if size >= 100 => (
                u64::from(u32_at(4)),
                u32_at(12),
                u64::from(u32_at(16)),
                u64::from(u32::MAX),
            ),
            1 if size >= 112 => (u64_at(4), u32_at(20), u64_at(24), u64::MAX),
            _ => return Ok(()),
        };
        // QuickTime epoch 为 1904-01-01。0 和全 1 表示缺失值，禁止将溢出日期交给本地时区转换。
        if created != 0 && created != missing && created <= 253_402_300_799 + 2_082_844_800 {
            info.creation_unix = Some(created as i64 - 2_082_844_800);
        }
        if scale > 0 && duration > 0 && duration != missing {
            info.duration = Some(duration as f64 / f64::from(scale));
        }
        Ok(())
    }

    fn read_keys(&mut self, meta: Bounds, info: &mut QuickTimeDetails) -> std::io::Result<()> {
        // Apple 设备直接写入 moov/meta，转码软件也会写 moov/udta/meta。
        // QuickTime meta 无 version/flags，ISO BMFF meta 带 4 字节前缀。
        let (children, keys) = if let Some(keys) = self.find(meta.clone(), b"keys")? {
            (meta, keys)
        } else {
            let children = meta.start.saturating_add(4)..meta.end;
            let Some(keys) = self.find(children.clone(), b"keys")? else {
                return Ok(());
            };
            (children, keys)
        };
        let size = keys.end - keys.start;
        if !(8..=524288).contains(&size) {
            return Ok(());
        }
        self.file.seek(SeekFrom::Start(keys.start))?;
        let mut table = vec![0; size as usize];
        self.file.read_exact(&mut table)?;
        let count = u32::from_be_bytes(table[4..8].try_into().unwrap());
        let mut rest = &table[8..];
        let mut fields = std::collections::HashMap::new();
        for index in 1..=count.min(4096) {
            let Some(header) = rest.get(..8) else { break };
            let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
            if size < 8 || size > rest.len() {
                break;
            }
            if &header[4..] == b"mdta" {
                if let Some(key) = rest[8..size].strip_prefix(b"com.apple.quicktime.") {
                    if matches!(
                        key,
                        b"content.identifier" | b"creationdate" | b"make" | b"model"
                    ) {
                        fields.insert(index, key);
                    }
                }
            }
            rest = &rest[size..];
        }
        if fields.is_empty() {
            return Ok(());
        }
        let Some(mut ilst) = self.find(children, b"ilst")? else {
            return Ok(());
        };
        while let Some(item) = self.next(&mut ilst)? {
            let Some(key) = fields.remove(&u32::from_be_bytes(item.kind)) else {
                continue;
            };
            let Some(data) = self.find(item.body, b"data")? else {
                continue;
            };
            let size = data.end - data.start;
            if !(9..=264).contains(&size) {
                continue;
            }
            let mut text = [0; 264];
            self.file.seek(SeekFrom::Start(data.start))?;
            self.file.read_exact(&mut text[..size as usize])?;
            if text[..4] != 1u32.to_be_bytes() {
                continue;
            }
            let Ok(value) = std::str::from_utf8(&text[8..size as usize]) else {
                continue;
            };
            let value = value.trim_matches('\0').trim();
            if value.is_empty() || value.chars().any(char::is_control) {
                continue;
            }
            match key {
                b"content.identifier" => info.identifier = Some(value.to_owned()),
                b"make" => info.make = Some(value.to_owned()),
                b"model" => info.model = Some(value.to_owned()),
                b"creationdate" => {
                    // 优先使用设备显式写入且带时区的拍摄日期。
                    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(value).or_else(|_| {
                        chrono::DateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f%z")
                    }) {
                        info.creation_unix = Some(dt.timestamp());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub fn quicktime_details(file: &mut File) -> std::io::Result<QuickTimeDetails> {
    let end = file.metadata()?.len();
    let mut movie = Movie {
        file,
        remaining: 4096,
    };
    let mut info = QuickTimeDetails::default();
    let mut top = 0..end;
    let mut payload = false;
    let mut moov = None;
    while let Some(atom) = movie.next(&mut top)? {
        match &atom.kind {
            b"mdat" => payload |= !atom.body.is_empty(),
            b"moov" => moov = Some(atom.body),
            _ => {}
        }
        if payload && moov.is_some() {
            break;
        }
    }
    let Some(mut moov) = moov else {
        return Ok(info);
    };
    let mut has_video = false;
    let mut meta = None;
    let mut udta = None;
    while let Some(atom) = movie.next(&mut moov)? {
        match &atom.kind {
            b"mvhd" => movie.movie_header(atom.body, &mut info)?,
            b"trak" if !has_video => has_video = movie.video_track(atom.body)?,
            b"meta" => meta = Some(atom.body),
            b"udta" => udta = Some(atom.body),
            _ => {}
        }
    }
    if let Some(meta) = meta {
        movie.read_keys(meta, &mut info)?;
    } else if let Some(udta) = udta {
        if let Some(meta) = movie.find(udta, b"meta")? {
            movie.read_keys(meta, &mut info)?;
        }
    }
    if !payload || !has_video {
        info.duration = None;
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct CountingReader {
        data: Cursor<Vec<u8>>,
        bytes: usize,
    }
    impl Read for CountingReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let count = self.data.read(buf)?;
            self.bytes += count;
            Ok(count)
        }
    }
    fn segment(jpeg: &mut Vec<u8>, marker: u8, payload: &[u8]) {
        jpeg.extend_from_slice(&[0xff, marker]);
        jpeg.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(payload);
    }
    #[test]
    fn jpeg_xmp_stops_at_app1_without_reading_image_payload() {
        let xml = r#"<x:xmpmeta GCamera:MotionPhoto="1" GCamera:MicroVideoOffset="4096" apple-fi:Identifier="live-123"/>"#;
        let mut jpeg = vec![0xff, 0xd8];
        segment(&mut jpeg, 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        segment(&mut jpeg, 0xe1, b"Exif\0\0");
        let mut xmp = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        xmp.extend_from_slice(xml.as_bytes());
        segment(&mut jpeg, 0xe1, &xmp);
        let header_len = jpeg.len();
        jpeg.extend_from_slice(&[0xff, 0xda]);
        jpeg.resize(jpeg.len() + 1024 * 1024, 0xab);
        let mut reader = CountingReader {
            data: Cursor::new(jpeg),
            bytes: 0,
        };
        let actual = read_jpeg_xmp_from(&mut reader).unwrap().unwrap();
        assert_eq!(actual, xml);
        assert_eq!(reader.bytes, header_len);
        let xmp = parse_xmp(&actual).unwrap();
        assert!(xmp.motion);
        assert_eq!(xmp.identifier.as_deref(), Some("live-123"));
        assert_eq!(xmp.legacy_offset, Some(4096));
    }

    fn embedded(xml: &str, trailer: &[u8]) -> File {
        use std::io::Write;
        let mut jpeg = vec![0xff, 0xd8];
        let mut packet = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        packet.extend_from_slice(xml.as_bytes());
        segment(&mut jpeg, 0xe1, &packet);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        jpeg.extend_from_slice(trailer);
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(&jpeg).unwrap();
        f
    }

    #[test]
    fn validates_legacy_and_directory_motion_ranges() {
        let mp4 = b"\0\0\0\x10ftypmp42\0\0\0\0";
        let legacy = "<x GCamera:MicroVideo='1' GCamera:MicroVideoOffset = '16'/>";
        let modern = "<x Camera:MotionPhoto='1'><Container:Item Item:Length='16' Item:Mime='video/mp4' Item:Semantic='MotionPhoto'/></x>";
        for xml in [legacy, modern] {
            assert_eq!(motion_photo_offset_in(&mut embedded(xml, mp4)), Some(16));
            assert_eq!(
                motion_photo_offset_in(&mut embedded(xml, b"not-a-video-file")),
                None
            );
            assert_eq!(motion_photo_offset_in(&mut embedded(xml, &[])), None);
        }
        let invalid = "<x GCamera:MicroVideo='1' GCamera:MicroVideoOffset='18446744073709551615'/>";
        assert_eq!(motion_photo_offset_in(&mut embedded(invalid, mp4)), None);
        assert!(parse_xmp("<x unrelated:Identifier='backup'/>")
            .unwrap()
            .identifier
            .is_none());
    }

    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut result = Vec::from((8 + payload.len() as u32).to_be_bytes());
        result.extend(kind);
        result.extend(payload);
        result
    }

    #[test]
    fn quicktime_reads_only_indexed_identifier_and_rejects_corrupt_length() {
        let mut keys = vec![0; 4];
        keys.extend(2u32.to_be_bytes());
        keys.extend(atom(b"mdta", b"other"));
        keys.extend(atom(b"mdta", b"com.apple.quicktime.content.identifier"));
        let data = atom(b"data", b"\0\0\0\x01\0\0\0\0live-id-2");
        let ilst = atom(b"ilst", &atom(&2u32.to_be_bytes(), &data));
        let mut body = vec![0; 4];
        body.extend(atom(b"keys", &keys));
        body.extend(ilst);
        let mut mov = atom(b"mdat", b"ignored");
        mov.extend(atom(b"moov", &atom(b"meta", &body)));
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), &mov).unwrap();
        assert_eq!(
            quicktime_details(&mut File::open(file.path()).unwrap())
                .unwrap()
                .identifier
                .as_deref(),
            Some("live-id-2")
        );
        let no_flags = atom(b"moov", &atom(b"meta", &body[4..]));
        std::fs::write(file.path(), no_flags).unwrap();
        assert_eq!(
            quicktime_details(&mut File::open(file.path()).unwrap())
                .unwrap()
                .identifier
                .as_deref(),
            Some("live-id-2")
        );
        let nested = atom(b"moov", &atom(b"udta", &atom(b"meta", &body)));
        std::fs::write(file.path(), nested).unwrap();
        assert_eq!(
            quicktime_details(&mut File::open(file.path()).unwrap())
                .unwrap()
                .identifier
                .as_deref(),
            Some("live-id-2")
        );
        mov[..4].copy_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(file.path(), &mov).unwrap();
        assert!(quicktime_details(&mut File::open(file.path()).unwrap())
            .unwrap()
            .identifier
            .is_none());
    }
    #[test]
    fn apple_note_requires_valid_typed_identifier_and_bounded_offset() {
        let mut note =
            b"Apple iOS\0\0\x01MM\0\x01\0\x11\0\x02\0\0\0\x06\0\0\0\x20\0\0\0\0abcde\0".to_vec();
        assert_eq!(apple_identifier(&note), Some("abcde"));
        for len in 0..note.len() {
            assert_eq!(apple_identifier(&note[..len]), None);
        }
        for index in [0, 12, 15, 17, 19, 20, 24] {
            let saved = note[index];
            note[index] = 0xff;
            assert_eq!(apple_identifier(&note), None);
            note[index] = saved;
        }
        assert!(parse_xmp(
            r#"<x dc:Identifier="not-live" myapple-fi:Identifier="also-unrelated"/>"#
        )
        .unwrap()
        .identifier
        .is_none());
    }

    #[test]
    fn jpeg_without_xmp_stops_before_entropy_data() {
        let mut reader = CountingReader {
            data: Cursor::new(vec![0xff, 0xd8, 0xff, 0xda, 0, 2, 1, 2, 3]),
            bytes: 0,
        };
        assert!(read_jpeg_xmp_from(&mut reader).unwrap().is_none());
        assert_eq!(reader.bytes, 4);
    }
    #[test]
    fn corrupt_segments_and_truncated_headers_are_safe() {
        for bytes in [
            vec![],
            vec![0xff],
            vec![0xff, 0xd8, 0xff, 0xe1, 0, 0],
            vec![0xff, 0xd8, 0xff, 0xe1, 0, 1],
            vec![0xff, 0xd8, 0xff, 0xe1, 0, 99],
            vec![0xff, 0xd8, 0xff, 0xff],
            vec![0xff, 0xd8, 0xff, 0xd9],
        ] {
            assert!(read_jpeg_xmp_from(Cursor::new(bytes)).unwrap().is_none());
        }
    }
    #[test]
    fn malformed_header_cannot_exceed_read_budget() {
        let mut jpeg = vec![0xff, 0xd8];
        for _ in 0..20 {
            segment(&mut jpeg, 0xe2, &vec![0; 60_000]);
        }
        let mut reader = CountingReader {
            data: Cursor::new(jpeg),
            bytes: 0,
        };
        assert!(read_jpeg_xmp_from(&mut reader).unwrap().is_none());
        assert!(reader.bytes <= 512 * 1024);
    }
}
