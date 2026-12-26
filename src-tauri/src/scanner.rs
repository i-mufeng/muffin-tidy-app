use anyhow::{bail, Context, Result};
#[cfg(test)]
use chrono::{DateTime, Local};
use nom_exif::{ExifTag, MediaKind, MediaParser, MediaSource, TrackInfo, TrackInfoTag};
use serde::{Deserialize, Serialize};
use std::path::Path;
use walkdir::WalkDir;

pub use tidy_core::MediaType;
use tidy_core::{
    time::{checked_wall, ExifDates},
    Policy, TimeEvidence,
};

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "snake_case")]
pub enum LiveType {
    Apple,
    Android,
    Huawei,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ScannedFile {
    pub id: String,
    pub revision: String,
    pub source_path: String,
    pub media_type: MediaType,
    pub capture_time: String,
    pub file_size: u64,
    pub live_type: Option<LiveType>,
    pub video_path: Option<String>,
    /// 视频时长（秒），仅视频文件有值
    pub duration: Option<f64>,
    pub exif_info: std::collections::HashMap<String, String>,
}

pub(crate) use tidy_core::format::{IMG_EXTS, VDO_EXTS};

#[derive(Debug, Clone, Serialize)]
pub struct ScanProgress {
    pub stage: &'static str,
    pub current: usize,
    pub total: usize,
}

#[derive(Debug)]
pub struct ScanOutput {
    pub files: Vec<ScannedFile>,
    pub warnings: Vec<String>,
    // Native-only. Avoid making a formerly paired item exportable as a single when a read fails.
    pub unreadable: std::collections::HashSet<std::path::PathBuf>,
}

#[derive(Default)]
struct Warnings {
    lines: Vec<String>,
    skipped: usize,
}

impl Warnings {
    fn record(&mut self, issue: impl std::fmt::Display) {
        if self.lines.len() < 8 {
            self.lines.push(issue.to_string());
        } else {
            self.skipped += 1;
        }
    }

    fn finish(mut self) -> Vec<String> {
        if self.skipped > 0 {
            self.lines.push(format!("另有 {} 条扫描警告", self.skipped));
        }
        self.lines
    }
}

/// 使用同一句柄获取文件标识、修改时间及属性更改时间，识别保留 mtime 的替换。
#[cfg(windows)]
fn stat_identity(path: &Path) -> Result<(std::fs::Metadata, String)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FileBasicInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
            BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES,
        },
    };
    let file = std::fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let meta = file.metadata()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut basic = FILE_BASIC_INFO::default();
    let handle = HANDLE(file.as_raw_handle());
    unsafe {
        GetFileInformationByHandle(handle, &mut info)?;
        // 部分外置磁盘没有独立的 ChangeTime，保留文件标识与创建时间。
        if GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of_val(&basic) as u32,
        )
        .is_err()
        {
            basic.ChangeTime = 0;
        }
    }
    Ok((
        meta,
        format!(
            "{}:{}:{}:{}",
            info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow, basic.ChangeTime
        ),
    ))
}

#[cfg(not(windows))]
fn stat_identity(path: &Path) -> Result<(std::fs::Metadata, String)> {
    let meta = std::fs::symlink_metadata(path)?;
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec()
        )
    };
    #[cfg(not(unix))]
    let id = String::new();
    Ok((meta, id))
}

fn file_revision(path: &Path) -> Result<(String, u64)> {
    use std::time::{SystemTime, UNIX_EPOCH};
    fn nanos(time: SystemTime) -> i128 {
        match time.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        }
    }
    let (meta, identity) = stat_identity(path)?;
    anyhow::ensure!(meta.is_file(), "仅支持普通文件");
    let modified = nanos(meta.modified()?);
    let created = meta.created().map(nanos).unwrap_or_default();
    let path = path.to_str().context("路径无法表示为 UTF-8")?;
    Ok((
        format!(
            "{}:{modified}:{}",
            meta.len(),
            hash_str(&format!("{created}:{identity}:{path}"))
        ),
        meta.len(),
    ))
}

pub fn revision(path: &Path, video: Option<&Path>) -> Result<String> {
    let (primary, _) = file_revision(path)?;
    if let Some(clip) = video.filter(|v| *v != path) {
        return Ok(format!("{}+{}", primary, file_revision(clip)?.0));
    }
    Ok(primary)
}

#[cfg(test)]
fn scan(
    dir: &Path,
    should_cancel: impl Fn() -> bool,
    on_progress: impl FnMut(ScanProgress),
) -> Result<Vec<ScannedFile>> {
    Ok(scan_with_warnings(dir, should_cancel, on_progress)?.files)
}

fn is_hidden(entry: &walkdir::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
        if entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0)
        {
            return true;
        }
    }
    entry.file_name().to_string_lossy().starts_with('.')
}

pub fn scan_with_warnings(
    dir: &Path,
    should_cancel: impl Fn() -> bool,
    mut on_progress: impl FnMut(ScanProgress),
) -> Result<ScanOutput> {
    let mut warnings = Warnings::default();
    let mut unreadable = std::collections::HashSet::new();
    let dir = dunce::canonicalize(dir)?;
    if !dir.is_dir() {
        bail!("扫描路径不是文件夹");
    }
    let mut files: Vec<ScannedFile> = Vec::new();
    let mut paths = Vec::new();
    let mut identifiers = Vec::new();
    let mut last_progress = std::time::Instant::now();
    on_progress(ScanProgress {
        stage: "discovering",
        current: 0,
        total: 0,
    });

    let mut entries = WalkDir::new(&dir)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter();
    while let Some(entry) = entries.next() {
        if should_cancel() {
            bail!("scan cancelled");
        }
        let entry = match entry {
            Ok(e) => e,
            Err(error) => {
                if let Some(path) = error.path() {
                    unreadable.insert(path.to_owned());
                }
                warnings.record(error);
                continue;
            }
        };
        let hidden = entry.depth() != 0 && is_hidden(&entry);
        if hidden || entry.path_is_symlink() {
            // A refresh must not split a previously authorized Live Photo
            // when one member or its parent is now hidden or redirected.
            if entry.file_type().is_dir() {
                entries.skip_current_dir();
            }
            unreadable.insert(entry.path().to_owned());
            if !hidden {
                warnings.record(format_args!("跳过链接 {}", entry.path().display()));
            }
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();

        let Some(media_type) = tidy_core::format::classify_extension(&ext) else {
            continue;
        };

        paths.push((path.to_path_buf(), ext, media_type));
        if last_progress.elapsed() >= std::time::Duration::from_millis(100) {
            on_progress(ScanProgress {
                stage: "discovering",
                current: paths.len(),
                total: 0,
            });
            last_progress = std::time::Instant::now();
        }
    }
    if should_cancel() {
        bail!("scan cancelled");
    }
    let total = paths.len();
    on_progress(ScanProgress {
        stage: "discovering",
        current: total,
        total: 0,
    });
    on_progress(ScanProgress {
        stage: "metadata",
        current: 0,
        total,
    });
    last_progress = std::time::Instant::now();
    for (index, (path, ext, media_type)) in paths.into_iter().enumerate() {
        if should_cancel() {
            bail!("scan cancelled");
        }
        let path = path.as_path();
        let (revision, file_size) = match file_revision(path) {
            Ok(value) => value,
            Err(e) => {
                unreadable.insert(path.to_owned());
                warnings.record(format_args!("无法读取 {}，{e}", path.display()));
                continue;
            }
        };
        let path_str = path.to_string_lossy().to_string();
        let id = hash_str(&path_str);
        let (metadata, duration, is_motion) = match read_metadata(path, &ext, &media_type) {
            Ok(data) => data,
            Err(e) => {
                unreadable.insert(path.to_owned());
                warnings.record(format_args!("无法读取 {}，{e}", path.display()));
                continue;
            }
        };
        let capture_time = metadata.capture_time;

        let (live_type, media_type_final, video_path) = if is_motion {
            // Android Motion Photo：视频内嵌在 JPG 内，video_path 指向自身
            // （前端用 mtidy-mphoto 协议从同一文件提取视频段）
            (
                Some(LiveType::Android),
                MediaType::Lpo,
                Some(path_str.clone()),
            )
        } else {
            (None, media_type, None)
        };

        let exif_info = metadata.exif_info;
        identifiers.push(metadata.content_identifier);

        files.push(ScannedFile {
            id,
            revision,
            source_path: path_str,
            media_type: media_type_final,
            capture_time,
            file_size,
            live_type,
            video_path,
            duration,
            exif_info,
        });
        if index + 1 == total || last_progress.elapsed() >= std::time::Duration::from_millis(100) {
            on_progress(ScanProgress {
                stage: "metadata",
                current: index + 1,
                total,
            });
            last_progress = std::time::Instant::now();
        }
    }
    if files.len() < total || total == 0 {
        on_progress(ScanProgress {
            stage: "metadata",
            current: total,
            total,
        });
    }
    pair_live_photos(&mut files, identifiers, &should_cancel, &mut on_progress)?;
    Ok(ScanOutput {
        files,
        warnings: warnings.finish(),
        unreadable,
    })
}

fn pair_live_photos(
    files: &mut Vec<ScannedFile>,
    identifiers: Vec<Option<String>>,
    should_cancel: &impl Fn() -> bool,
    on_progress: &mut impl FnMut(ScanProgress),
) -> Result<()> {
    use tidy_core::{
        pairing::{self, Decision, Evidence, Options},
        MemberRole, Observation, Policy,
    };

    let total = files.len();
    let mut last_progress = std::time::Instant::now();
    on_progress(ScanProgress {
        stage: "pairing",
        current: 0,
        total,
    });
    if identifiers.len() != total {
        bail!("扫描结果和实况标识数量不一致");
    }

    let mut observations = Vec::with_capacity(total);
    for (file, id) in files.iter().zip(&identifiers) {
        if should_cancel() {
            bail!("scan cancelled");
        }
        observations.push(Observation {
            path: Path::new(&file.source_path),
            media_type: file.media_type.clone(),
            content_id: id.as_deref(),
            make: file.exif_info.get("品牌").map(String::as_str),
            duration: file.duration,
        });
    }
    let plan = pairing::pair(
        &observations,
        Options::new(Policy::Workspace023),
        |_, _| false, // 工作区只使用扫描阶段缓存的轨道证据。
        should_cancel,
        |current| {
            if last_progress.elapsed() >= std::time::Duration::from_millis(100) {
                on_progress(ScanProgress {
                    stage: "pairing",
                    current,
                    total,
                });
                last_progress = std::time::Instant::now();
            }
        },
    )
    .map_err(|_| anyhow::anyhow!("scan cancelled"))?;
    drop(observations);

    for (ii, member) in plan.members.iter().enumerate() {
        if should_cancel() {
            bail!("scan cancelled");
        }
        if member.role != MemberRole::Still {
            continue;
        }
        let Decision::Paired {
            partner: vi,
            evidence,
        } = member.decision
        else {
            continue;
        };
        let (primary, motion) = if ii < vi {
            let (before, after) = files.split_at_mut(vi);
            (&mut before[ii], &after[0])
        } else {
            let (before, after) = files.split_at_mut(ii);
            (&mut after[0], &before[vi])
        };
        primary.media_type = MediaType::Lpo;
        primary.live_type = Some(if evidence == Evidence::FilenameHuawei {
            LiveType::Huawei
        } else {
            LiveType::Apple
        });
        primary.video_path = Some(motion.source_path.clone());
        primary.file_size = primary.file_size.saturating_add(motion.file_size);
        primary.revision.push('+');
        primary.revision.push_str(&motion.revision);
    }

    if should_cancel() {
        bail!("scan cancelled");
    }
    // 只折叠已明确配对的外部视频，保留未配对成员和内嵌动态图。
    let mut index = 0;
    files.retain(|_| {
        let keep = plan.members[index].role != MemberRole::Motion;
        index += 1;
        keep
    });
    on_progress(ScanProgress {
        stage: "pairing",
        current: total,
        total,
    });
    if should_cancel() {
        bail!("scan cancelled");
    }
    Ok(())
}

// 文件属性可读并不表示内容可读（例如 Windows 独占锁）。同一文件的 EXIF、XMP
// 和视频元数据复用一个只读句柄。保留无元数据的普通媒体，明确上报 I/O 错误。
pub(crate) fn camera_label(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let kind = if VDO_EXTS.contains(&ext.as_str()) {
        MediaType::Vdo
    } else {
        MediaType::Img
    };
    let (metadata, _, _) = read_metadata(path, &ext, &kind).ok()?;
    let tags = metadata.exif_info;
    Some(format!(
        "{} {}",
        tags.get("品牌").map(String::as_str).unwrap_or(""),
        tags.get("型号")?
    ))
}

fn read_metadata(
    path: &Path,
    ext: &str,
    kind: &MediaType,
) -> std::io::Result<(ImageMetadata, Option<f64>, bool)> {
    let mut file = std::fs::File::open(path)?;
    if matches!(kind, MediaType::Vdo) {
        let (meta, duration) = extract_video_metadata(path, ext, &mut file)?;
        return Ok((meta, duration, false));
    }
    let mut meta = extract_image_metadata(path, &mut file)?;
    let mut motion = false;
    if matches!(ext, "jpg" | "jpeg" | "jpe") {
        let (is_motion, id) = crate::livephoto::read_xmp_data(&mut file)?;
        meta.content_identifier = meta.content_identifier.or(id);
        motion = is_motion;
    }
    Ok((meta, None, motion))
}

fn optional_metadata<T>(result: Result<T, nom_exif::Error>) -> std::io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        // nom-exif 内部预读已用完小文件或达到解析预算时也会产生 Io。
        // 保留可打开的媒体，并允许后续独立解析 XMP。
        Err(nom_exif::Error::Io(err))
            if err.raw_os_error().is_none()
                && matches!(
                    err.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::Unsupported
                ) =>
        {
            Ok(None)
        }
        Err(nom_exif::Error::Io(err)) => Err(err),
        Err(_) => Ok(None),
    }
}

fn other_track_metadata(
    input: impl std::io::Read + std::io::Seek,
) -> std::io::Result<Option<TrackInfo>> {
    let Some(ms) = optional_metadata(MediaSource::seekable(input))? else {
        return Ok(None);
    };
    // nom-exif 对 JPEG 的 parse_track 会读到 EOF 以寻找视频尾部。
    // 错误的扩展名不能让任意大的 JPEG 进入该路径。
    if ms.kind() != MediaKind::Track {
        return Ok(None);
    }
    optional_metadata(MediaParser::new().parse_track(ms))
}

fn time_components(
    value: nom_exif::ExifDateTime,
) -> Option<(chrono::NaiveDateTime, Option<chrono::FixedOffset>)> {
    match value.aware() {
        Some(dt) => Some((checked_wall(dt)?, Some(*dt.offset()))),
        None => Some((value.into_naive(), None)),
    }
}

fn workspace_time(value: TimeEvidence) -> Option<String> {
    value
        .calendar(Policy::Workspace023)
        .map(|date| date.format("%Y-%m-%d %H:%M:%S").to_string())
}

fn extract_video_metadata(
    path: &Path,
    ext: &str,
    file: &mut std::fs::File,
) -> std::io::Result<(ImageMetadata, Option<f64>)> {
    let mut meta = ImageMetadata::fallback(path);
    if matches!(ext, "mov" | "mp4" | "m4v" | "3gp" | "3g2") {
        let movie = crate::livephoto::quicktime_details(file)?;
        meta.content_identifier = movie.identifier;
        if let Some(date) = movie.creation.and_then(workspace_time) {
            meta.capture_time = date;
        }
        for (key, value) in [("品牌", movie.make), ("型号", movie.model)] {
            if let Some(value) = value {
                meta.exif_info.insert(key.into(), value);
            }
        }
        return Ok((meta, movie.duration));
    }
    let Some(track) = other_track_metadata(file)? else {
        return Ok((meta, None));
    };
    let duration = track
        .get(TrackInfoTag::DurationMs)
        .and_then(|v| v.as_u64().or_else(|| v.as_u32().map(u64::from)))
        .filter(|&value| value > 0 && value < u64::MAX)
        .map(|value| value as f64 / 1000.0);
    if let Some(date) = track
        .get(TrackInfoTag::CreateDate)
        .and_then(|v| v.as_datetime())
        .and_then(time_components)
        .and_then(|(wall, offset)| TimeEvidence::video_track(wall, offset))
        .and_then(workspace_time)
    {
        meta.capture_time = date;
    }
    for (key, tag) in [("品牌", TrackInfoTag::Make), ("型号", TrackInfoTag::Model)] {
        if let Some(value) = track.get(tag).and_then(|v| v.as_str()) {
            meta.exif_info
                .insert(key.into(), value.chars().take(256).collect());
        }
    }
    Ok((meta, duration))
}

fn file_mtime_str(path: &Path) -> String {
    std::fs::metadata(path)
        .and_then(|m| TimeEvidence::fallback(Policy::Workspace023, &m))
        .ok()
        .and_then(workspace_time)
        .unwrap_or_else(|| "Unknown".to_string())
}

struct ImageMetadata {
    capture_time: String,
    exif_info: std::collections::HashMap<String, String>,
    content_identifier: Option<String>,
}

impl ImageMetadata {
    fn fallback(path: &Path) -> Self {
        Self {
            capture_time: file_mtime_str(path),
            exif_info: Default::default(),
            content_identifier: None,
        }
    }
}

/// 一次 EXIF 遍历同时收集时间、展示字段与配对标识；配对阶段不再打开原图。
fn extract_image_metadata(path: &Path, file: &mut std::fs::File) -> std::io::Result<ImageMetadata> {
    let mut result = ImageMetadata::fallback(path);
    let Some(ms) = optional_metadata(MediaSource::seekable(file))? else {
        return Ok(result);
    };
    let Some(iter) = optional_metadata(MediaParser::new().parse_exif(ms))? else {
        return Ok(result);
    };
    let mut dates = ExifDates::default();
    for entry in iter {
        let tag = entry.tag().tag();
        if matches!(
            tag,
            Some(ExifTag::DateTimeOriginal) | Some(ExifTag::CreateDate)
        ) {
            let observed = entry
                .value()
                .and_then(|v| v.as_datetime())
                .and_then(time_components)
                .map(|(wall, offset)| TimeEvidence::exif(wall, offset));
            dates.observe(
                Policy::Workspace023,
                tag == Some(ExifTag::DateTimeOriginal),
                observed,
            );
            continue;
        }
        if tag == Some(ExifTag::MakerNote) {
            if let Some(id) = entry
                .value()
                .and_then(|v| v.as_undefined())
                .and_then(crate::livephoto::apple_identifier)
            {
                result.content_identifier = Some(id.to_owned());
            }
        }
        if entry.tag().code() == 0x9999 && result.content_identifier.is_none() {
            result.content_identifier = entry
                .value()
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .map(str::to_owned);
        }
        let key = match tag {
            Some(ExifTag::Make) => "品牌",
            Some(ExifTag::Model) => "型号",
            Some(ExifTag::FNumber) => "光圈",
            Some(ExifTag::ISOSpeedRatings) => "ISO",
            Some(ExifTag::ExposureTime) => "快门",
            Some(ExifTag::FocalLength) => "焦距",
            _ => continue,
        };
        if let Some(v) = entry.value() {
            let mut value = v.to_string().chars().take(256).collect::<String>();
            if key == "光圈" {
                value.insert_str(0, "f/");
            }
            result.exif_info.insert(key.to_owned(), value);
        }
    }
    if let Some(date) = dates.best().and_then(workspace_time) {
        result.capture_time = date;
    }
    Ok(result)
}

fn hash_str(s: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_mtime_and_extreme_offsets_do_not_invent_capture_dates() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(file_mtime_str(&root.path().join("missing.jpg")), "Unknown");
        let east = chrono::FixedOffset::east_opt(3600).unwrap();
        let extreme = DateTime::<chrono::Utc>::MAX_UTC.with_timezone(&east);
        assert!(time_components(nom_exif::ExifDateTime::Aware(extreme)).is_none());
    }

    #[test]
    fn scan_stops_when_cancelled() {
        let error = scan(Path::new("."), || true, |_| {}).unwrap_err();
        assert_eq!(error.to_string(), "scan cancelled");
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;
    struct Fixture {
        path: std::path::PathBuf,
        _dir: tempfile::TempDir,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                path: dunce::canonicalize(dir.path()).unwrap(),
                _dir: dir,
            }
        }
        fn file(&self, name: &str) {
            std::fs::write(self.path.join(name), []).unwrap();
        }
    }

    #[test]
    fn empty_directory_reports_all_stage_boundaries() {
        let dir = Fixture::new();
        let mut progress = Vec::new();
        assert!(scan(&dir.path, || false, |p| progress.push(p))
            .unwrap()
            .is_empty());
        for stage in ["discovering", "metadata", "pairing"] {
            assert!(progress
                .iter()
                .any(|p| p.stage == stage && p.current == 0 && p.total == 0));
        }
        assert_eq!(progress.last().unwrap().stage, "pairing");
    }

    // CI 不依赖 ffmpeg：构造 3 秒 QuickTime 轨道的容器元数据。
    fn short_mov() -> Vec<u8> {
        mov_with_id(None)
    }
    fn mov_with_id(id: Option<&str>) -> Vec<u8> {
        versioned_mov(id, 0, 0, 1000, 3000)
    }

    fn versioned_mov(
        id: Option<&str>,
        mvhd_version: u8,
        tkhd_version: u8,
        scale: u32,
        duration: u64,
    ) -> Vec<u8> {
        fn atom(tag: &[u8; 4], contents: &[u8]) -> Vec<u8> {
            let mut out = ((contents.len() + 8) as u32).to_be_bytes().to_vec();
            out.extend(tag);
            out.extend(contents);
            out
        }
        let mut result = atom(b"ftyp", b"qt  \0\0\0\0qt  ");
        let mut mvhd = vec![mvhd_version, 0, 0, 0];
        let date = 3_786_912_000u32; // 2024-01-01 UTC
        if mvhd_version == 1 {
            mvhd.extend(u64::from(date).to_be_bytes());
            mvhd.extend(u64::from(date).to_be_bytes());
            mvhd.extend(scale.to_be_bytes());
            mvhd.extend(duration.to_be_bytes());
        } else {
            mvhd.extend(date.to_be_bytes());
            mvhd.extend(date.to_be_bytes());
            mvhd.extend(scale.to_be_bytes());
            mvhd.extend((duration as u32).to_be_bytes());
        }
        mvhd.extend([0; 80]);
        let mut moov = atom(b"mvhd", &mvhd);
        let mut tkhd = vec![0u8; if tkhd_version == 1 { 88 } else { 76 }];
        tkhd[0] = tkhd_version;
        tkhd.extend((480u32 << 16).to_be_bytes());
        tkhd.extend((360u32 << 16).to_be_bytes());
        let mut trak = atom(b"tkhd", &tkhd);
        trak.extend(atom(b"mdia", &atom(b"hdlr", b"\0\0\0\0\0\0\0\0vide")));
        moov.extend(atom(b"trak", &trak));
        if let Some(id) = id {
            let mut keys = vec![0; 4];
            keys.extend(1u32.to_be_bytes());
            keys.extend(atom(b"mdta", b"com.apple.quicktime.content.identifier"));
            let mut meta = atom(b"keys", &keys);
            let mut payload = b"\0\0\0\x01\0\0\0\0".to_vec();
            payload.extend(id.as_bytes());
            meta.extend(atom(
                b"ilst",
                &atom(&1u32.to_be_bytes(), &atom(b"data", &payload)),
            ));
            moov.extend(atom(b"meta", &meta));
        }
        result.extend(atom(b"moov", &moov));
        result.extend(atom(b"mdat", &[1; 4096]));
        result
    }

    #[test]
    fn quicktime_versions_use_correct_timestamp_timescale_and_video_dimensions() {
        let dir = Fixture::new();
        let path = dir.path.join("p.mov");
        let date = DateTime::from_timestamp(1_704_067_200, 0)
            .unwrap()
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        for mvhd in [0, 1] {
            for tkhd in [0, 1] {
                std::fs::write(&path, versioned_mov(None, mvhd, tkhd, 1000, 3000)).unwrap();
                let files = scan(&dir.path, || false, |_| {}).unwrap();
                assert_eq!(files[0].duration, Some(3.0));
                assert_eq!(files[0].capture_time, date);
            }
        }
        dir.file("p.jpg");
        assert_eq!(scan(&dir.path, || false, |_| {}).unwrap().len(), 1);
    }

    #[test]
    fn a_five_digit_movie_year_falls_back_to_file_time() {
        let dir = Fixture::new();
        let path = dir.path.join("wrong-year.mov");
        let mut bytes = versioned_mov(None, 1, 1, 1000, 3000);
        let offset = bytes.windows(4).position(|w| w == b"mvhd").unwrap() + 8;
        bytes[offset..offset + 8].copy_from_slice(&255_600_000_000u64.to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        let files = scan(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(files[0].capture_time, file_mtime_str(&path));
    }

    #[test]
    fn invalid_movie_timing_or_track_version_cannot_hide_a_clip_even_with_an_identifier() {
        let dir = Fixture::new();
        let image = dir.path.join("p.jpg");
        let mut packet =
            b"http://ns.adobe.com/xap/1.0/\0<x apple-fi:Identifier='live-id' />".to_vec();
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend(((packet.len() + 2) as u16).to_be_bytes());
        jpeg.append(&mut packet);
        jpeg.extend([0xff, 0xd9]);
        std::fs::write(&image, jpeg).unwrap();
        for (mvhd, tkhd, scale, duration) in [
            (0, 0, 0, 3000),
            (1, 1, 0, 3000),
            (0, 0, 1000, 0),
            (0, 0, 1000, u64::from(u32::MAX)),
            (1, 1, 1000, u64::MAX),
            (2, 1, 1000, 3000),
            (1, 2, 1000, 3000),
        ] {
            std::fs::write(
                dir.path.join("clip.mov"),
                versioned_mov(Some("live-id"), mvhd, tkhd, scale, duration),
            )
            .unwrap();
            let output = scan_with_warnings(&dir.path, || false, |_| {}).unwrap();
            assert!(output.warnings.is_empty(), "{:?}", output.warnings);
            let files = output.files;
            assert_eq!(
                files.len(),
                2,
                "mvhd={mvhd} tkhd={tkhd} scale={scale} duration={duration} {files:?}"
            );
            assert!(files
                .iter()
                .all(|f| f.duration.is_none() && f.video_path.is_none()));
        }
        std::fs::write(
            dir.path.join("clip.mov"),
            versioned_mov(Some("live-id"), 1, 1, 1000, 3000),
        )
        .unwrap();
        assert_eq!(scan(&dir.path, || false, |_| {}).unwrap().len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn exclusive_lock_on_either_member_warns_and_never_publishes_the_unreadable_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = Fixture::new();
        let image = dir.path.join("p.jpg");
        let clip = dir.path.join("p.mov");
        image::RgbImage::new(8, 8).save(&image).unwrap();
        std::fs::write(&clip, short_mov()).unwrap();
        let run = || scan_with_warnings(&dir.path, || false, |_| {}).unwrap();
        let pair = run();
        assert!(pair.warnings.is_empty());
        assert_eq!(pair.files.len(), 1);
        assert!(pair.files[0].video_path.is_some());
        for path in [&image, &clip] {
            let lock = std::fs::File::options()
                .read(true)
                .share_mode(0)
                .open(path)
                .unwrap();
            let blocked = run();
            assert_eq!(blocked.warnings.len(), 1);
            assert!(blocked.warnings[0].contains(path.to_str().unwrap()));
            assert_eq!(blocked.files.len(), 1);
            assert_ne!(Path::new(&blocked.files[0].source_path), path);
            assert!(blocked.files[0].video_path.is_none());
            drop(lock);
            let again = run();
            assert!(again.warnings.is_empty());
            assert_eq!(again.files[0].revision, pair.files[0].revision);
        }
    }

    #[test]
    fn jpeg_disguised_as_video_only_reads_the_sniff_header() {
        let mut data = vec![0xff, 0xd8, 0xff, 0xd9];
        data.resize(1024 * 1024, 0);
        let mut input = std::io::Cursor::new(data);
        assert!(other_track_metadata(&mut input).unwrap().is_none());
        assert!(input.position() <= 128);
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, input.get_ref()).unwrap();
        let movie = crate::livephoto::quicktime_details(&mut file).unwrap();
        assert!(movie.duration.is_none());
        assert_eq!(std::io::Seek::stream_position(&mut file).unwrap(), 8);
    }

    #[test]
    fn maker_note_pairs_renamed_mov_only_when_track_is_usable() {
        let dir = Fixture::new();
        let id = "D72EBF6F-AB86-4FDA-8E21-728FFA54D852";
        let mut jpeg = b"\xff\xd8\xff\xe0\0\x04\0\0\xff\xe1\0\x79Exif\0\0".to_vec();
        jpeg.extend(b"MM\0\x2a\0\0\0\x08\0\x01\x87\x69\0\x04\0\0\0\x01\0\0\0\x1a\0\0\0\0");
        jpeg.extend(b"\0\x01\x92\x7c\0\x07\0\0\0\x45\0\0\0\x2c\0\0\0\0");
        jpeg.extend(b"Apple iOS\0\0\x01MM\0\x01\0\x11\0\x02\0\0\0\x25\0\0\0\x20\0\0\0\0");
        jpeg.extend(id.as_bytes());
        jpeg.extend(b"\0\xff\xd9");
        jpeg.resize(4096, 0);
        let image = dir.path.join("shot.jpg");
        std::fs::write(&image, jpeg).unwrap();
        assert_eq!(
            extract_image_metadata(&image, &mut std::fs::File::open(&image).unwrap())
                .unwrap()
                .content_identifier
                .as_deref(),
            Some(id)
        );
        let movie = dir.path.join("renamed.MOV");
        let mut clip = mov_with_id(Some(&id.to_ascii_lowercase()));
        std::fs::write(&movie, &clip).unwrap();
        let files = scan(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(files.len(), 1);
        assert!(matches!(files[0].live_type, Some(LiveType::Apple)));
        let pos = clip.windows(4).position(|tag| tag == b"trak").unwrap();
        clip[pos..pos + 4].copy_from_slice(b"free");
        std::fs::write(movie, &clip).unwrap();
        let independent = scan(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(independent.len(), 2);
    }

    #[test]
    fn batch_scan_reports_totals_and_preserves_unpaired_files() {
        let dir = Fixture::new();
        for i in 0..300 {
            dir.file(&format!("photo-{i}.jpg"));
        }
        for i in (0..300).step_by(2) {
            std::fs::write(dir.path.join(format!("photo-{i}.mov")), short_mov()).unwrap();
        }
        dir.file("notes.txt");
        let mut progress = Vec::new();
        let files = scan(&dir.path, || false, |p| progress.push(p)).unwrap();
        assert_eq!(files.len(), 300);
        assert_eq!(
            files
                .iter()
                .filter(|f| matches!(f.media_type, MediaType::Lpo))
                .count(),
            150
        );
        for stage in ["metadata", "pairing"] {
            let updates: Vec<_> = progress.iter().filter(|p| p.stage == stage).collect();
            assert_eq!(updates.first().unwrap().current, 0);
            assert_eq!(updates.last().unwrap().current, 450);
            assert!(updates.iter().all(|p| p.total == 450));
            assert!(updates.windows(2).all(|p| p[0].current <= p[1].current));
        }
    }

    #[test]
    fn cancellation_is_observed_at_metadata_and_pairing_boundaries() {
        for stage in ["discovering", "metadata", "pairing"] {
            let dir = Fixture::new();
            dir.file("image.jpg");
            let cancelled = std::cell::Cell::new(false);
            let error = scan(
                &dir.path,
                || cancelled.get(),
                |p| {
                    if p.stage == stage {
                        cancelled.set(true);
                    }
                },
            )
            .unwrap_err();
            assert_eq!(error.to_string(), "scan cancelled");
        }
    }

    #[test]
    fn invalid_root_is_an_error() {
        let dir = Fixture::new();
        assert!(scan(&dir.path.join("missing"), || false, |_| {}).is_err());
        dir.file("file.jpg");
        assert!(scan(&dir.path.join("file.jpg"), || false, |_| {}).is_err());
    }
    #[test]
    fn invalid_exif_preserves_mtime_fallback() {
        let dir = Fixture::new();
        dir.file("plain.jpg");
        let path = dir.path.join("plain.jpg");
        let files = scan(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(files[0].capture_time, file_mtime_str(&path));
        assert!(files[0].exif_info.is_empty());
    }

    #[test]
    fn one_exif_pass_extracts_time_camera_and_identifier() {
        let dir = Fixture::new();
        let fields: [(u16, &[u8]); 4] = [
            (0x9004, b"2020:03:04 11:11:11\0"),
            (0x010f, b"CameraBrand\0"),
            (0x9003, b"2024:05:06 12:34:56\0"),
            (0x9999, b"content-identifier-123\0"),
        ];
        let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
        tiff.extend_from_slice(&(fields.len() as u16).to_le_bytes());
        let mut offset = 8 + 2 + fields.len() * 12 + 4;
        for (tag, value) in fields {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&2u16.to_le_bytes()); // ASCII
            tiff.extend_from_slice(&(value.len() as u32).to_le_bytes());
            tiff.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += value.len();
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        for (_, value) in fields {
            tiff.extend_from_slice(value);
        }
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        let path = dir.path.join("exif.jpg");
        jpeg.resize(4096, 0);
        std::fs::write(&path, jpeg).unwrap();
        let meta = extract_image_metadata(&path, &mut std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(meta.capture_time, "2024-05-06 12:34:56");
        assert_eq!(
            meta.exif_info.get("品牌").map(String::as_str),
            Some("CameraBrand")
        );
        assert_eq!(
            meta.content_identifier.as_deref(),
            Some("content-identifier-123")
        );
    }

    #[test]
    fn cached_identifiers_pair_different_names_without_reopening_files() {
        let make = |path: &str, media_type| ScannedFile {
            id: path.into(),
            revision: String::new(),
            source_path: path.into(),
            media_type,
            capture_time: "Unknown".into(),
            file_size: 0,
            live_type: None,
            video_path: None,
            duration: None,
            exif_info: Default::default(),
        };
        let mut files = vec![
            make("/nonexistent/photo.jpg", MediaType::Img),
            make("/nonexistent/clip.mov", MediaType::Vdo),
        ];
        files[1].duration = Some(3.0);
        pair_live_photos(
            &mut files,
            vec![Some("live-id".into()), Some("live-id".into())],
            &|| false,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(files.len(), 1);
        assert!(matches!(files[0].live_type, Some(LiveType::Apple)));
        assert_eq!(
            files[0].video_path.as_deref(),
            Some("/nonexistent/clip.mov")
        );
    }

    #[test]
    fn selected_dot_root_is_scanned_and_nested_hidden_folders_are_skipped() {
        let dir = tempfile::Builder::new()
            .prefix(".tidy-test")
            .tempdir()
            .unwrap();
        std::fs::create_dir(dir.path().join(".hidden")).unwrap();
        for name in ["kept.jpg", ".hidden/x.jpg", ".skip.jpg"] {
            std::fs::write(dir.path().join(name), []).unwrap();
        }
        let output = scan_with_warnings(dir.path(), || false, |_| {}).unwrap();
        assert!(output.warnings.is_empty());
        assert_eq!(output.files.len(), 1);
        assert!(output.files[0].source_path.ends_with("kept.jpg"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_hidden_children_are_skipped_but_selected_root_is_scanned() {
        use windows::{
            core::HSTRING,
            Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN},
        };
        let dir = Fixture::new();
        let subdir = dir.path.join("nested");
        std::fs::create_dir(&subdir).unwrap();
        dir.file("nested/inside.jpg");
        dir.file("outside.jpg");
        dir.file("skip.jpg");
        for path in [&dir.path, &subdir, &dir.path.join("skip.jpg")] {
            unsafe {
                SetFileAttributesW(&HSTRING::from(path.as_os_str()), FILE_ATTRIBUTE_HIDDEN)
                    .unwrap();
            }
        }
        let result = scan_with_warnings(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(result.files.len(), 1);
        assert!(result.files[0].source_path.ends_with("outside.jpg"));
        assert!(result.unreadable.contains(&subdir));
        assert!(result.unreadable.contains(&dir.path.join("skip.jpg")));
        assert_eq!(scan(&subdir, || false, |_| {}).unwrap().len(), 1);
    }

    #[test]
    fn disappeared_files_generate_bounded_warnings() {
        let dir = Fixture::new();
        for i in 0..12 {
            dir.file(&format!("{i}.jpg"));
        }
        let output = scan_with_warnings(
            &dir.path,
            || false,
            |p| {
                if p.stage == "metadata" && p.current == 0 {
                    for i in 0..12 {
                        std::fs::remove_file(dir.path.join(format!("{i}.jpg"))).unwrap();
                    }
                }
            },
        )
        .unwrap();
        assert!(output.files.is_empty());
        assert_eq!(output.warnings.len(), 9);
        assert_eq!(output.warnings.last().unwrap(), "另有 4 条扫描警告");
    }

    #[test]
    fn generic_mp4_and_ambiguous_pairs_stay_independent() {
        let dir = Fixture::new();
        for name in [
            "photo.jpg",
            "photo.mp4",
            "x.heic",
            "x.dng",
            "x.mov",
            "video.png",
            "video.mov",
        ] {
            dir.file(name);
        }
        let files = scan(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(files.len(), 7);
        assert!(files.iter().all(|file| file.video_path.is_none()));
    }

    #[test]
    fn name_cannot_override_conflicting_ids_or_long_clip() {
        let dir = Fixture::new();
        for name in ["test.jpg", "other.mov"] {
            dir.file(name);
        }
        let mut files = scan(&dir.path, || false, |_| {}).unwrap();
        for f in &mut files {
            f.source_path = f.source_path.replace("other.mov", "test.mov");
            f.duration = Some(3.0);
        }
        pair_live_photos(
            &mut files,
            vec![Some("aa".into()), Some("bb".into())],
            &|| false,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(files.len(), 2);
        for f in &mut files {
            f.duration = Some(6.0);
        }
        pair_live_photos(&mut files, vec![None, None], &|| false, &mut |_| {}).unwrap();
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn cancellation_at_final_pairing_progress_discards_the_scan() {
        let dir = Fixture::new();
        dir.file("image.jpg");
        let cancelled = std::cell::Cell::new(false);
        let result = scan(
            &dir.path,
            || cancelled.get(),
            |event| {
                if event.stage == "pairing" && event.current == event.total {
                    cancelled.set(true);
                }
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "scan cancelled");
    }

    #[test]
    fn video_first_mp4_uses_cached_identifier_or_camera_evidence() {
        let dir = Fixture::new();
        dir.file("photo.jpg");
        dir.file("photo.mp4");
        let mut original = scan(&dir.path, || false, |_| {}).unwrap();
        original.sort_by_key(|f| f.media_type != MediaType::Vdo);
        assert_eq!(original.len(), 2);
        original[0].duration = Some(3.0);
        original[1].exif_info.insert("品牌".into(), "HONOR".into());
        let revision = format!("{}+{}", original[1].revision, original[0].revision);
        for exact in [true, false] {
            let mut files = original.clone();
            let id = exact.then(|| "shared".to_string());
            let mut progress = Vec::new();
            pair_live_photos(&mut files, vec![id.clone(), id], &|| false, &mut |p| {
                progress.push(p.current);
            })
            .unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].source_path, original[1].source_path);
            assert_eq!(files[0].video_path.as_ref(), Some(&original[0].source_path));
            assert_eq!(files[0].revision, revision);
            assert!(matches!(
                (&files[0].live_type, exact),
                (Some(LiveType::Apple), true) | (Some(LiveType::Huawei), false)
            ));
            assert_eq!(progress.first(), Some(&0));
            assert_eq!(progress.last(), Some(&2));
        }
        let cancelled = std::cell::Cell::new(false);
        let error = pair_live_photos(
            &mut original,
            vec![None, None],
            &|| cancelled.get(),
            &mut |_| cancelled.set(true),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "scan cancelled");
        assert_eq!(original.len(), 2);
        assert!(original.iter().all(|file| file.video_path.is_none()));
    }

    #[test]
    fn paired_revision_and_total_size_include_both_members() {
        let dir = Fixture::new();
        let image = dir.path.join("photo.jpg");
        let video = dir.path.join("photo.mov");
        std::fs::write(&image, [1, 2]).unwrap();
        std::fs::write(&video, short_mov()).unwrap();
        let files = scan(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].file_size, 2 + short_mov().len() as u64);
        assert_eq!(files[0].revision, revision(&image, Some(&video)).unwrap());
        std::fs::write(&video, [1, 2, 3, 4]).unwrap();
        assert_ne!(files[0].revision, revision(&image, Some(&video)).unwrap());
        assert_eq!(
            revision(&image, None).unwrap(),
            revision(&image, Some(&image)).unwrap()
        );
    }

    #[test]
    fn empty_corrupt_or_missing_video_track_does_not_hide_photo() {
        let dir = Fixture::new();
        let mut no_video = short_mov();
        let pos = no_video.windows(4).position(|s| s == b"vide").unwrap();
        no_video[pos..pos + 4].copy_from_slice(b"soun");
        let mut truncated = short_mov();
        truncated.truncate(truncated.len() - 32);
        for (i, bytes) in [vec![], vec![1; 8192], no_video, truncated]
            .into_iter()
            .enumerate()
        {
            image::RgbImage::new(8, 8)
                .save(dir.path.join(format!("x{i}.jpg")))
                .unwrap();
            std::fs::write(dir.path.join(format!("x{i}.mov")), bytes).unwrap();
        }
        let files = scan(&dir.path, || false, |_| {}).unwrap();
        assert_eq!(files.len(), 8);
        assert!(files.iter().all(|f| f.video_path.is_none()));
    }

    #[test]
    fn replacement_with_same_mtime_and_length_changes_revision() {
        let dir = Fixture::new();
        let path = dir.path.join("a.jpg");
        std::fs::write(&path, [1, 2, 3]).unwrap();
        let old_time =
            filetime::FileTime::from_last_modification_time(&std::fs::metadata(&path).unwrap());
        let old = revision(&path, None).unwrap();
        std::fs::rename(&path, dir.path.join("a-old")).unwrap();
        std::fs::write(&path, [4, 5, 6]).unwrap();
        filetime::set_file_mtime(&path, old_time).unwrap();
        assert_eq!(
            old_time,
            filetime::FileTime::from_last_modification_time(&std::fs::metadata(&path).unwrap())
        );
        assert_ne!(old, revision(&path, None).unwrap());
    }

    /// Metadata-only synthetic workload, not a 100 GiB image decode benchmark.
    /// Run explicitly: cargo test scan_20k_files_and_sparse_100gib -- --ignored --nocapture
    #[test]
    #[ignore = "creates 20,000 files and one sparse 100 GiB media fixture"]
    fn scan_20k_files_and_sparse_100gib() {
        use std::io::Write;
        let dir = Fixture::new();
        for i in 0..20_000 {
            dir.file(&format!("photo-{i}.jpg"));
        }
        let sparse_path = dir.path.join("sparse-100gib.jpg");
        let mut sparse = std::fs::File::create(&sparse_path).unwrap();
        sparse.write_all(&[0xff, 0xd8, 0xff, 0xd9]).unwrap();
        // NTFS 普通文件的 set_len 可能预留全部空间。先显式开启并确认稀疏属性。
        #[cfg(windows)]
        {
            use std::os::windows::{fs::MetadataExt, process::CommandExt};
            use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE;
            let util = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/fsutil.exe");
            let status = std::process::Command::new(util)
                .args(["sparse", "setflag"])
                .arg(&sparse_path)
                .creation_flags(0x08000000)
                .status()
                .unwrap();
            assert!(status.success());
            assert_ne!(
                sparse.metadata().unwrap().file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE.0,
                0
            );
        }
        sparse.set_len(100 * 1024 * 1024 * 1024).unwrap();
        drop(sparse);
        let start = std::time::Instant::now();
        let mut updates = 0;
        let files = scan(&dir.path, || false, |_| updates += 1).unwrap();
        assert_eq!(files.len(), 20_001);
        assert_eq!(
            files.iter().map(|f| f.file_size).sum::<u64>(),
            100 * 1024 * 1024 * 1024
        );
        assert!(updates >= 6);
        println!(
            "metadata-only: {} files, 100 GiB sparse logical size, {:?}, {} progress updates",
            files.len(),
            start.elapsed(),
            updates
        );
    }
}
