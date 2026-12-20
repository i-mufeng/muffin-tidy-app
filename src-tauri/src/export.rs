//! 按逻辑媒体分组导出。目标文件经过校验后才以排他方式落位。
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Local};
use filetime::FileTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::scanner::{self, MediaType};

/// 单个时间戳目录下同前缀文件的最大序号，溢出即报错而非静默丢文件。
const MAX_SEQ: u32 = 9999;

// ─────────────────────────── 前后端数据契约 ────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportItem {
    pub source_path: String,
    pub media_type: MediaType,
    pub revision: String,
    /// "YYYY-MM-DD HH:MM:SS"（与 scanner 输出一致），解析失败回退源文件 mtime。
    pub capture_time: String,
    /// 实况照片配对视频。安卓动态照片视频内嵌于 JPG，此值等于 source_path，导出时不重复复制。
    pub video_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportOptions {
    pub target: String,
    pub source_dir: String,
    /// true=按拍摄日期归档并重命名（YYYY/MM/前缀-时间戳-序号）；false=平铺到目标并保留原文件名。
    pub organize_by_date: bool,
    /// true=内容去重（批内 SHA-256 去重 + 目标已存在相同内容则跳过）。
    pub dedup: bool,
    /// true=只计算计划、不实际写文件。
    pub dry_run: bool,
}

#[derive(Clone, Serialize)]
pub struct ExportProgress {
    pub done: usize,
    pub total: usize,
    pub current: String,
}

#[derive(Default, Serialize)]
pub struct ExportSummary {
    pub exported_img: u32,
    pub exported_vdo: u32,
    pub exported_lpo: u32,
    /// 实际落地的文件数（实况照片成对导出时为 2）。
    pub copied_files: u32,
    pub skipped_dedup: u32,
    pub skipped_conflict: u32,
    pub skipped_error: u32,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// 本次导出的清单日志路径（写在目标目录；预演模式为 None）。
    pub log_path: Option<String>,
}

fn directory(path: &Path) -> Result<PathBuf> {
    let real =
        dunce::canonicalize(path).with_context(|| format!("目录不可用：{}", path.display()))?;
    ensure!(real.is_dir(), "不是目录：{}", path.display());
    Ok(real)
}

// 只用作比较键。Windows 的短路径和长路径可能分别带有普通、扩展长度前缀。
// I/O 仍然保留原生路径，不把规范化的字符串拿去打开文件。
pub(crate) fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        let prefix = components.next();
        let mut key = match prefix {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::VerbatimDisk(disk) => PathBuf::from(format!("{}:\\", char::from(disk))),
                Prefix::VerbatimUNC(host, share) => Path::new(r"\\").join(host).join(share),
                _ => return PathBuf::from(path.to_string_lossy().to_lowercase()),
            },
            _ => return path.to_owned(),
        };
        for part in components {
            if !matches!(part, Component::RootDir) {
                key.push(part.as_os_str());
            }
        }
        PathBuf::from(key.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    path.to_owned()
}

pub(crate) fn is_direct_path(path: &Path) -> bool {
    dunce::canonicalize(path).is_ok_and(|real| path_key(&real) == path_key(path))
}

pub fn validate_target(target: &Path, source_dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let target = directory(target)?;
    let source = directory(source_dir)?;
    let (t, s) = (path_key(&target), path_key(&source));
    ensure!(
        !t.starts_with(&s) && !s.starts_with(&t),
        "目标目录和源目录必须彼此独立"
    );
    Ok((target, source))
}

// 年月子目录可能已被设置为目录联接。逐层复核后才创建下一层。
fn output_dir(root: &Path, time: &DateTime<Local>, opts: &ExportOptions) -> Result<PathBuf> {
    let mut dir = root.to_owned();
    if opts.organize_by_date {
        for component in [time.format("%Y").to_string(), time.format("%m").to_string()] {
            dir.push(component);
            match fs::symlink_metadata(&dir) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if opts.dry_run {
                        continue;
                    }
                    if let Err(e) = fs::create_dir(&dir) {
                        if e.kind() != std::io::ErrorKind::AlreadyExists {
                            return Err(e.into());
                        }
                    }
                }
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
            ensure!(
                path_key(&directory(&dir)?) == path_key(&dir),
                "目标子目录重定向：{}",
                dir.display()
            );
        }
    }
    Ok(dir)
}

fn digest(reader: &mut impl Read) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash.finalize().into())
}

// 暂存文件只由创建它的进程管理。支持删除挂起标记的 Windows 文件系统
// 可在进程被强制结束后回收未提交的副本，不用扫描或删除目标里的其他临时文件。
struct StagedFile {
    file: NamedTempFile,
    #[cfg(windows)]
    delete_pending: bool,
}

#[cfg(windows)]
fn set_delete_pending(file: &fs::File, delete: bool) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
        },
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    // SAFETY: the file owns the live handle and the buffer spans exactly one FILE_DISPOSITION_INFO.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&info) as u32,
        )?;
    }
    Ok(())
}

impl StagedFile {
    fn new(dir: &Path) -> std::io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(".mtidy-").suffix(".partial").rand_bytes(12);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{
                DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            };
            let file = builder
                .make_in(dir, |path| {
                    fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create_new(true)
                        .access_mode((DELETE | FILE_GENERIC_READ | FILE_GENERIC_WRITE).0)
                        .open(path)
                })
                .or_else(|e| {
                    if e.kind() == std::io::ErrorKind::PermissionDenied {
                        builder.tempfile_in(dir)
                    } else {
                        Err(e)
                    }
                })?;
            let delete_pending = set_delete_pending(file.as_file(), true).is_ok();
            Ok(Self {
                file,
                delete_pending,
            })
        }
        #[cfg(not(windows))]
        {
            Ok(Self {
                file: builder.tempfile_in(dir)?,
            })
        }
    }

    fn persist_noclobber(self, dst: &Path) -> std::io::Result<fs::File> {
        #[cfg(windows)]
        if self.delete_pending {
            set_delete_pending(self.file.as_file(), false)?;
        }
        self.file.persist_noclobber(dst).map_err(|e| e.error)
    }
}

struct Member<'a> {
    src: &'a Path,
    hash: [u8; 32],
    bytes: u64,
}

impl<'a> Member<'a> {
    fn read(src: &'a Path, source_root: &Path) -> Result<Self> {
        ensure!(
            src.is_absolute()
                && path_key(src).starts_with(path_key(source_root))
                && is_direct_path(src)
                && fs::symlink_metadata(src)?.is_file(),
            "文件不在源目录内或不可用：{}",
            src.display()
        );
        let mut file = fs::File::open(src)?;
        let bytes = file.metadata()?.len();
        ensure!(bytes > 0, "空文件：{}", src.display());
        let hash = digest(&mut file)?;
        ensure!(
            file.stream_position()? == bytes,
            "读取时源文件已变化：{}",
            src.display()
        );
        Ok(Self { src, hash, bytes })
    }

    fn name(
        &self,
        item: &ExportItem,
        ts: &DateTime<Local>,
        seq: u32,
        organize: bool,
    ) -> Result<String> {
        let ext = self
            .src
            .extension()
            .and_then(|ext| ext.to_str())
            .context("无效扩展名")?;
        if organize {
            return Ok(format!(
                "{}-{}-{:02}.{}",
                prefix(&item.media_type),
                ts.format("%Y%m%d%H%M%S"),
                seq,
                ext.to_lowercase()
            ));
        }
        let stem = self
            .src
            .file_stem()
            .and_then(|n| n.to_str())
            .context("无效文件名")?;
        Ok(if seq == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{seq:02}.{ext}")
        })
    }

    fn stage(&self, dir: &Path) -> Result<StagedFile> {
        let mut input = fs::File::open(self.src)?;
        let meta = input.metadata()?;
        let mut staged = StagedFile::new(dir)?;
        let temp = &mut staged.file;
        let copied = std::io::copy(&mut input, temp)?;
        ensure!(copied == self.bytes, "复制长度不符");
        temp.as_file().sync_all()?;
        temp.rewind()?;
        ensure!(
            digest(temp.as_file_mut())? == self.hash,
            "副本校验失败或源文件已变化"
        );
        filetime::set_file_handle_times(
            temp.as_file(),
            Some(FileTime::from_last_access_time(&meta)),
            Some(FileTime::from_last_modification_time(&meta)),
        )
        .context("无法保留文件时间")?;
        Ok(staged)
    }
}

struct Placement {
    dst: PathBuf,
    existing: bool,
}

fn unchanged_copy(path: &Path, hash: &[u8; 32]) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path)?.is_file()
            && is_direct_path(path)
            && digest(&mut fs::File::open(path)?)? == *hash,
        "已有副本已变化：{}",
        path.display()
    );
    Ok(())
}

fn require_free(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => bail!("导出期间目标被占用：{}", path.display()),
    }
}

// 多个文件无法一次性原子提交。把所有耗时读回放在前面，再统一检查空位。
fn check_group(members: &[Member<'_>], plan: &[Placement], live: bool) -> Result<()> {
    for (member, placement) in members.iter().zip(plan).filter(|(_, p)| p.existing) {
        unchanged_copy(&placement.dst, &member.hash)?;
    }
    if live {
        let mut bases = HashSet::new();
        for p in plan {
            if !bases.insert(p.dst.with_extension("")) {
                continue;
            }
            for ext in ["jpg", "jpeg", "jpe", "heic", "heif", "mov", "mp4"] {
                let other = p.dst.with_extension(ext);
                if !plan
                    .iter()
                    .any(|entry| path_key(&entry.dst) == path_key(&other))
                {
                    require_free(&other)?;
                }
            }
        }
    }
    for p in plan.iter().filter(|p| !p.existing) {
        require_free(&p.dst)?;
    }
    Ok(())
}

enum Outcome {
    Exported,
    Duplicate,
    Existing,
}

// 和扫描器的文件名配对规则一致，同一目录内忽略主名大小写。
// 保留扩展名集合，避免把两组不同格式的实况拼成一个四文件组。
fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

#[derive(Default)]
struct DirectoryIndex {
    names: HashMap<String, HashSet<PathBuf>>,
    sequences: HashMap<String, BTreeSet<u32>>,
    reserved: HashSet<String>,
    next_free: HashMap<Vec<String>, u32>,
}

impl DirectoryIndex {
    fn read(dir: &Path) -> Result<Self> {
        let mut index = Self::default();
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(index),
            Err(err) => return Err(err.into()),
        };
        for entry in entries {
            let path = entry?.path();
            let name = stem(&path);
            if let Some((base, seq)) = name.rsplit_once('-') {
                if let Ok(n @ 1..=MAX_SEQ) = seq.parse::<u32>() {
                    index.sequences.entry(base.into()).or_default().insert(n);
                }
            }
            index.names.entry(name).or_default().insert(path_key(&path));
        }
        Ok(index)
    }

    fn candidate(
        &self,
        paths: Vec<PathBuf>,
        members: &[Member<'_>],
        dedup: bool,
    ) -> Result<Option<Vec<Placement>>> {
        for dst in &paths {
            let base = stem(dst);
            if self.reserved.contains(&base) {
                return Ok(None);
            }
            if let Some(taken) = self.names.get(&base) {
                // 旁车不属于实况组。只有旁车没有媒体时仍保留该主名，避免误绑定。
                let mut media = taken
                    .iter()
                    .filter(|p| {
                        p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                            let ext = e.to_ascii_lowercase();
                            scanner::IMG_EXTS.contains(&ext.as_str())
                                || scanner::VDO_EXTS.contains(&ext.as_str())
                        })
                    })
                    .peekable();
                if !dedup
                    || media.peek().is_none()
                    || media.any(|p| !paths.iter().any(|d| path_key(d) == *p))
                {
                    return Ok(None);
                }
            }
        }
        let mut group = Vec::with_capacity(paths.len());
        for (dst, member) in paths.into_iter().zip(members) {
            let existing = match fs::symlink_metadata(&dst) {
                Ok(meta)
                    if dedup
                        && meta.is_file()
                        && meta.len() == member.bytes
                        && digest(&mut fs::File::open(&dst)?)? == member.hash =>
                {
                    true
                }
                Ok(_) => return Ok(None),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.into()),
            };
            group.push(Placement { dst, existing });
        }
        Ok(Some(group))
    }
}

#[derive(Default)]
struct Batch {
    seen: HashMap<Vec<[u8; 32]>, Vec<PathBuf>>,
    directories: HashMap<PathBuf, DirectoryIndex>,
    log: Vec<String>,
    summary: ExportSummary,
}

impl Batch {
    fn plan(
        &mut self,
        members: &[Member<'_>],
        item: &ExportItem,
        ts: &DateTime<Local>,
        dir: &Path,
        opts: &ExportOptions,
    ) -> Result<Vec<Placement>> {
        let index = match self.directories.entry(dir.to_owned()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(DirectoryIndex::read(dir)?)
            }
        };
        let paths = |seq| {
            members
                .iter()
                .map(|m| Ok(dir.join(m.name(item, ts, seq, opts.organize_by_date)?)))
                .collect::<Result<Vec<_>>>()
        };
        if opts.dedup {
            // 先查完整副本，再补残缺组，最后填空号。目标中的空号不代表后面没有副本。
            let mut existing = BTreeSet::new();
            for path in paths(1)? {
                let name = stem(&path);
                if index.names.contains_key(&name) {
                    existing.insert(1);
                }
                let base = if opts.organize_by_date {
                    name.strip_suffix("-01").context("归档序号无效")?
                } else {
                    &name
                };
                if let Some(numbers) = index.sequences.get(base) {
                    existing.extend(numbers);
                }
            }
            let mut partial = None;
            for seq in existing {
                if let Some(group) = index.candidate(paths(seq)?, members, true)? {
                    if group.iter().all(|p| p.existing) {
                        return Ok(group);
                    }
                    if partial.is_none() && group.iter().any(|p| p.existing) {
                        partial = Some(group);
                    }
                }
            }
            if let Some(group) = partial {
                return Ok(group);
            }
        }
        // 相同主名序列共享已占用的前缀。失败或部分写入后重置游标。
        let series: Vec<_> = paths(1)?.iter().map(|path| stem(path)).collect();
        let start = index.next_free.get(&series).copied().unwrap_or(1);
        for seq in start..=MAX_SEQ {
            if let Some(group) = index.candidate(paths(seq)?, members, false)? {
                index.next_free.insert(series, seq + 1);
                return Ok(group);
            }
        }
        bail!("未找到可用的导出文件名")
    }

    fn one(
        &mut self,
        item: &ExportItem,
        opts: &ExportOptions,
        source: &Path,
        target: &Path,
    ) -> Result<Outcome> {
        let src = Path::new(&item.source_path);
        let video = item.video_path.as_deref().map(Path::new);
        ensure!(
            matches!(item.media_type, MediaType::Lpo) == video.is_some(),
            "实况文件信息不完整"
        );
        let verify = || -> Result<()> {
            ensure!(
                scanner::revision(src, video)? == item.revision,
                "文件已变化，请刷新后重新筛选"
            );
            Ok(())
        };
        verify()?;
        let mut members = vec![Member::read(src, source)?];
        if let Some(path) = video.filter(|p| *p != src) {
            members.push(
                Member::read(path, source)
                    .with_context(|| format!("配对视频不可读：{}", path.display()))?,
            );
        }
        verify()?;
        let key: Vec<_> = members.iter().map(|m| m.hash).collect();
        if let Some(previous) = self.seen.get(&key) {
            if !opts.dry_run {
                for (path, hash) in previous.iter().zip(&key) {
                    unchanged_copy(path, hash)
                        .with_context(|| format!("无法确认批内副本：{}", path.display()))?;
                }
                verify()?;
            }
            return Ok(Outcome::Duplicate);
        }
        let ts = parse_time(item)?;
        let dir = output_dir(target, &ts, opts)?;
        let plan = self.plan(&members, item, &ts, &dir, opts)?;
        let mut staged = Vec::new();
        for (m, p) in members.iter().zip(&plan) {
            if !p.existing && !opts.dry_run {
                staged.push((
                    m.src,
                    &p.dst,
                    m.stage(&dir)
                        .with_context(|| format!("暂存失败：{}", m.src.display()))?,
                ));
            }
        }
        verify()?;
        if !opts.dry_run {
            ensure!(
                path_key(&directory(&dir)?) == path_key(&dir),
                "目标目录已变化"
            );
            check_group(&members, &plan, video.is_some())?;
            verify()?;
            let mut written = None;
            for (from, to, temp) in staged {
                if let Err(error) = temp.persist_noclobber(to) {
                    if let Some(first) = written {
                        bail!(
                            "实况只写入了 {first}，请检查配对后重试。{} 写入失败：{}",
                            to.display(),
                            error
                        );
                    }
                    return Err(error).with_context(|| format!("写入失败：{}", to.display()));
                }
                written = Some(to.display());
                self.summary.copied_files += 1;
                self.log
                    .push(format!("[导出] {} -> {}", from.display(), to.display()));
            }
        } else {
            self.summary.copied_files += plan.iter().filter(|p| !p.existing).count() as u32;
        }
        let mut copied = false;
        let index = self.directories.get_mut(&dir).context("缺少导出目录索引")?;
        for p in &plan {
            index.reserved.insert(stem(&p.dst));
            if p.existing {
                if !opts.dry_run {
                    self.log.push(format!("[已有] {}", p.dst.display()));
                }
            } else {
                copied = true;
            }
        }
        if opts.dedup {
            self.seen
                .insert(key, plan.into_iter().map(|p| p.dst).collect());
        }
        Ok(if copied {
            Outcome::Exported
        } else {
            Outcome::Existing
        })
    }
}

pub fn run(
    items: &[ExportItem],
    opts: &ExportOptions,
    mut notify: impl FnMut(ExportProgress),
) -> Result<ExportSummary> {
    ensure!(!items.is_empty(), "没有可导出的媒体");
    let (target, source) = validate_target(Path::new(&opts.target), Path::new(&opts.source_dir))?;
    let started = Local::now();
    let total = items.len();
    let mut batch = Batch::default();
    let mut last = std::time::Instant::now();
    for (i, item) in items.iter().enumerate() {
        let path = Path::new(&item.source_path);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if i == 0 || last.elapsed() >= std::time::Duration::from_millis(100) {
            notify(ExportProgress {
                done: i,
                total,
                current: name.to_string(),
            });
            last = std::time::Instant::now();
        }
        match batch.one(item, opts, &source, &target) {
            Ok(Outcome::Exported) => match item.media_type {
                MediaType::Img => batch.summary.exported_img += 1,
                MediaType::Vdo => batch.summary.exported_vdo += 1,
                MediaType::Lpo => batch.summary.exported_lpo += 1,
            },
            Ok(Outcome::Duplicate) => {
                batch.summary.skipped_dedup += 1;
                if !opts.dry_run {
                    batch.log.push(format!("[重复] {}", item.source_path));
                }
            }
            Ok(Outcome::Existing) => batch.summary.skipped_conflict += 1,
            Err(e) => {
                batch.summary.skipped_error += 1;
                for index in batch.directories.values_mut() {
                    index.next_free.clear();
                }
                if batch.summary.errors.len() < 100 {
                    batch.summary.errors.push(format!("{name}：{e:#}"));
                }
                if !opts.dry_run {
                    batch
                        .log
                        .push(format!("[失败] {}：{e:#}", item.source_path));
                }
            }
        }
    }
    if !opts.dry_run {
        match write_export_log(&target, &started, opts, &batch.summary, &batch.log) {
            Ok(path) => batch.summary.log_path = Some(path.to_string_lossy().into_owned()),
            Err(e) => batch
                .summary
                .warnings
                .push(format!("导出日志未能保存：{e:#}")),
        }
    }
    notify(ExportProgress {
        done: total,
        total,
        current: String::new(),
    });
    Ok(batch.summary)
}
fn write_export_log(
    target: &Path,
    started: &DateTime<Local>,
    opts: &ExportOptions,
    summary: &ExportSummary,
    lines: &[String],
) -> Result<PathBuf> {
    ensure!(
        path_key(&directory(target)?) == path_key(target),
        "目标目录已变化"
    );
    let mut log = tempfile::Builder::new()
        .prefix(&format!(
            "muffin-tidy-export-{}-",
            started.format("%Y%m%d-%H%M%S")
        ))
        .suffix(".log")
        .tempfile_in(target)?;
    let divider = "─".repeat(60);
    let mut out = String::new();
    out.push_str("# Muffin Tidy 导出日志\n");
    out.push_str(&format!(
        "时间    : {}\n",
        started.format("%Y-%m-%d %H:%M:%S")
    ));
    out.push_str(&format!("源目录  : {}\n", opts.source_dir));
    out.push_str(&format!("目标目录: {}\n", opts.target));
    out.push_str(&format!(
        "模式    : {} | 智能去重: {}\n",
        if opts.organize_by_date {
            "按日期归档重命名"
        } else {
            "保留原名平铺"
        },
        if opts.dedup { "开" } else { "关" },
    ));
    out.push_str(&divider);
    out.push('\n');
    for l in lines {
        out.push_str(l);
        out.push('\n');
    }
    out.push_str(&divider);
    out.push('\n');
    out.push_str(&format!(
        "完整导出: {} 项 / 实际写入 {} 个文件（图片 {} · 视频 {} · 实况 {}）\n",
        summary.exported_img + summary.exported_vdo + summary.exported_lpo,
        summary.copied_files,
        summary.exported_img,
        summary.exported_vdo,
        summary.exported_lpo,
    ));
    out.push_str(&format!(
        "跳过(重复): {}  跳过(冲突): {}  失败: {}\n",
        summary.skipped_dedup, summary.skipped_conflict, summary.skipped_error,
    ));

    log.write_all(out.as_bytes())?;
    log.as_file().sync_all()?;
    let (_, path) = log.keep()?;
    Ok(path)
}
fn prefix(t: &MediaType) -> &'static str {
    match t {
        MediaType::Img => "Img",
        MediaType::Vdo => "Vdo",
        MediaType::Lpo => "Lpo",
    }
}

fn parse_time(item: &ExportItem) -> Result<DateTime<Local>> {
    if let Some(date) = tidy_core::time::workspace_export_time(&item.capture_time) {
        return Ok(date);
    }
    tidy_core::TimeEvidence::fallback(
        tidy_core::Policy::Workspace023,
        &fs::metadata(&item.source_path)?,
    )?
    .legacy_local()
    .context("文件时间超出支持范围")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    struct Library {
        _temp: TempDir,
        src: PathBuf,
        dst: PathBuf,
        opts: ExportOptions,
    }
    impl Library {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            // Match the scanner and validate_target even when TEMP contains an 8.3 alias.
            let root = dunce::canonicalize(temp.path()).unwrap();
            let src = root.join("input");
            let dst = root.join("output");
            fs::create_dir(&src).unwrap();
            fs::create_dir(&dst).unwrap();
            let opts = ExportOptions {
                source_dir: src.to_str().unwrap().into(),
                target: dst.to_str().unwrap().into(),
                organize_by_date: true,
                dedup: true,
                dry_run: false,
            };
            Self {
                _temp: temp,
                src,
                dst,
                opts,
            }
        }
        fn put(&self, name: &str, img: &[u8], video: Option<&[u8]>) -> ExportItem {
            let src = self.src.join(format!("{name}.jpg"));
            fs::write(&src, img).unwrap();
            let mov = video.map(|data| {
                let path = src.with_extension("mov");
                fs::write(&path, data).unwrap();
                path
            });
            ExportItem {
                source_path: src.to_str().unwrap().into(),
                revision: scanner::revision(&src, mov.as_deref()).unwrap(),
                media_type: if mov.is_some() {
                    MediaType::Lpo
                } else {
                    MediaType::Img
                },
                capture_time: "2024-02-03 12:34:56".into(),
                video_path: mov.map(|p| p.to_str().unwrap().into()),
            }
        }
        fn export(&self, items: &[ExportItem]) -> ExportSummary {
            run(items, &self.opts, |_| {}).unwrap()
        }
        fn output(&self, stem: &str) -> PathBuf {
            self.dst.join("2024/02").join(stem)
        }
    }

    #[test]
    fn unknown_capture_text_uses_the_source_mtime() {
        let lib = Library::new();
        let mut file = lib.put("source", b"contents", None);
        file.capture_time = "Unknown".into();
        let modified = fs::metadata(&file.source_path).unwrap().modified().unwrap();
        assert_eq!(
            parse_time(&file).unwrap(),
            DateTime::<Local>::from(modified)
        );
    }

    #[test]
    fn scanned_files_export_from_an_aliased_directory_without_allowing_overlap() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("input");
        let dst = temp.path().join("output");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(src.join("image.jpg"), b"photo").unwrap();
        let selected = dst.join("..").join("input");
        let direct = dunce::canonicalize(&src).unwrap();
        assert!(validate_target(&selected, &direct).is_err());
        let mut scan = scanner::scan_with_warnings(&selected, || false, |_| {}).unwrap();
        assert_eq!(scan.files.len(), 1);
        let file = scan.files.pop().unwrap();
        assert_eq!(Path::new(&file.source_path), direct.join("image.jpg"));
        let item = ExportItem {
            source_path: file.source_path,
            media_type: file.media_type,
            revision: file.revision,
            capture_time: file.capture_time,
            video_path: file.video_path,
        };
        let opts = ExportOptions {
            source_dir: selected.to_str().unwrap().into(),
            target: dst.to_str().unwrap().into(),
            organize_by_date: false,
            dedup: true,
            dry_run: false,
        };
        let result = run(&[item], &opts, |_| {}).unwrap();
        assert_eq!(result.copied_files, 1, "{:?}", result.errors);
        assert_eq!(fs::read(dst.join("image.jpg")).unwrap(), b"photo");
    }

    #[test]
    fn roots_must_be_disjoint_and_members_must_belong_to_source() {
        let lib = Library::new();
        let inner = lib.src.join("target");
        fs::create_dir(&inner).unwrap();
        assert!(validate_target(&lib.src, &lib.src).is_err());
        assert!(validate_target(&inner, &lib.src).is_err());
        assert!(validate_target(&lib.src, &inner).is_err());
        let other = Library::new();
        let file = other.put("not-selected", b"private", None);
        assert_eq!(lib.export(&[file]).skipped_error, 1);
    }

    #[test]
    fn sidecars_do_not_trigger_duplicates_or_prevent_pair_repair() {
        let lib = Library::new();
        let file = lib.put("live", b"image", Some(b"video"));
        let primary = lib.output("Lpo-20240203123456-01.jpg");
        fs::create_dir_all(primary.parent().unwrap()).unwrap();
        let sidecar = primary.with_extension("xmp");
        fs::write(&sidecar, b"metadata").unwrap();
        fs::write(&primary, b"image").unwrap();
        assert_eq!(lib.export(std::slice::from_ref(&file)).copied_files, 1);
        assert_eq!(fs::read(primary.with_extension("mov")).unwrap(), b"video");
        assert_eq!(lib.export(&[file]).skipped_conflict, 1);
        assert_eq!(fs::read(sidecar).unwrap(), b"metadata");
        let photo = lib.put("photo", b"new", None);
        let orphan = lib.output("Img-20240203123456-01.json");
        fs::write(&orphan, b"other").unwrap();
        assert_eq!(lib.export(&[photo]).copied_files, 1);
        assert!(!orphan.with_extension("jpg").exists());
        assert!(lib.output("Img-20240203123456-02.jpg").exists());
    }

    #[cfg(windows)]
    #[test]
    fn long_and_short_paths_cannot_disguise_overlaps_or_break_deep_exports() {
        assert_eq!(
            path_key(Path::new(r"\\?\UNC\server\share\Photos")),
            path_key(Path::new(r"\\server\share\photos"))
        );
        assert_eq!(
            path_key(Path::new(r"\\?\D:\Photos")),
            path_key(Path::new(r"d:\photos"))
        );
        let mut lib = Library::new();
        let deep = lib.src.join("a".repeat(125)).join("b".repeat(125));
        fs::create_dir_all(&deep).unwrap();
        assert!(validate_target(&deep, &lib.src).is_err());
        assert!(validate_target(&lib.src, &deep).is_err());
        let src = deep.join("照片.jpg");
        fs::write(&src, b"media").unwrap();
        assert!(is_direct_path(&src));
        let item = ExportItem {
            source_path: src.to_string_lossy().into_owned(),
            revision: scanner::revision(&src, None).unwrap(),
            media_type: MediaType::Img,
            capture_time: "2024-02-03 12:34:56".into(),
            video_path: None,
        };
        let dest = lib.dst.join("a".repeat(125)).join("b".repeat(125));
        fs::create_dir_all(&dest).unwrap();
        lib.opts.target = dest.to_string_lossy().into_owned();
        let outcome = lib.export(&[item]);
        assert_eq!(outcome.copied_files, 1, "{:?}", outcome.errors);
        assert!(Path::new(&outcome.log_path.unwrap()).is_file());
        assert_eq!(
            fs::read(dest.join("2024/02/Img-20240203123456-01.jpg")).unwrap(),
            b"media"
        );
    }

    #[test]
    fn damaged_or_changed_pair_is_not_reported_as_success() {
        let lib = Library::new();
        let missing = lib.put("missing", b"a", Some(b"b"));
        fs::remove_file(missing.video_path.as_ref().unwrap()).unwrap();
        let changed = lib.put("changed", b"a", Some(b"b"));
        fs::write(&changed.source_path, b"longer").unwrap();
        let good = lib.put("ok", b"a", Some(b"b"));
        let summary = lib.export(&[missing, changed, good]);
        assert_eq!(
            (
                summary.skipped_error,
                summary.exported_lpo,
                summary.copied_files
            ),
            (2, 1, 2)
        );
    }

    #[test]
    fn plans_and_executes_whole_groups_without_overwriting() {
        let mut lib = Library::new();
        let first = lib.put("first", b"image", Some(b"v1"));
        let second = lib.put("second", b"image", Some(b"v2"));
        let items = [first.clone(), second, first];
        lib.opts.dry_run = true;
        let dry = lib.export(&items);
        assert_eq!((dry.copied_files, dry.skipped_dedup), (4, 1));
        assert!(fs::read_dir(&lib.dst).unwrap().next().is_none());
        lib.opts.dry_run = false;
        let result = lib.export(&items);
        assert_eq!(
            (
                result.exported_lpo,
                result.copied_files,
                result.skipped_dedup
            ),
            (2, 4, 1)
        );
        let img = lib.output("Lpo-20240203123456-01.jpg");
        let mov = img.with_extension("mov");
        let mov2 = lib.output("Lpo-20240203123456-02.mov");
        assert_eq!(fs::read(&mov).unwrap(), b"v1");
        assert_eq!(fs::read(&mov2).unwrap(), b"v2");
        assert_eq!(
            fs::read(&items[0].source_path).unwrap(),
            fs::read(&img).unwrap()
        );
        fs::remove_file(&mov).unwrap();
        let retry = lib.export(&items);
        assert_eq!((retry.copied_files, retry.skipped_conflict), (1, 1));
        assert_eq!(fs::read(&mov).unwrap(), b"v1");
        assert_ne!(retry.log_path, result.log_path);
    }

    #[test]
    fn occupied_companion_moves_both_members_to_next_sequence() {
        let lib = Library::new();
        let item = lib.put("phone", b"img", Some(b"movie"));
        let dest = lib.output("Lpo-20240203123456-01.mov");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"saved").unwrap();
        let result = lib.export(&[item]);
        assert_eq!(result.copied_files, 2);
        assert_eq!(fs::read(&dest).unwrap(), b"saved");
        assert!(!dest.with_extension("jpg").exists());
        assert_eq!(
            fs::read(lib.output("Lpo-20240203123456-02.mov")).unwrap(),
            b"movie"
        );
    }

    #[test]
    fn flat_copy_preserves_name_and_embedded_video_is_a_single_file() {
        let mut lib = Library::new();
        lib.opts.organize_by_date = false;
        let mut file = lib.put("照片", b"motion", None);
        file.media_type = MediaType::Lpo;
        file.video_path = Some(file.source_path.clone());
        let src = Path::new(&file.source_path);
        file.revision = scanner::revision(src, Some(src)).unwrap();
        let result = lib.export(&[file.clone(), file.clone()]);
        assert_eq!(
            (
                result.exported_lpo,
                result.copied_files,
                result.skipped_dedup
            ),
            (1, 1, 1)
        );
        assert_eq!(fs::read(lib.dst.join("照片.jpg")).unwrap(), b"motion");
        lib.opts.dedup = false;
        assert_eq!(lib.export(&[file]).copied_files, 1);
        assert_eq!(fs::read(lib.dst.join("照片-02.jpg")).unwrap(), b"motion");
    }

    #[test]
    fn retry_looks_past_numbering_holes_and_partial_pairs() {
        let lib = Library::new();
        let a = lib.put("one", b"photo", Some(b"movie-a"));
        let b = lib.put("two", b"photo", Some(b"movie-b"));
        assert_eq!(lib.export(&[a, b.clone()]).copied_files, 4);
        let first = lib.output("Lpo-20240203123456-01.jpg");
        fs::remove_file(first.with_extension("mov")).unwrap();
        assert_eq!(lib.export(std::slice::from_ref(&b)).skipped_conflict, 1);
        fs::remove_file(first).unwrap();
        assert_eq!(lib.export(&[b]).skipped_conflict, 1);
    }

    #[test]
    fn live_pairs_reserve_whole_stems_across_extensions_and_batches() {
        let lib = Library::new();
        let a = lib.put("one", b"one", Some(b"video"));
        let mut b = lib.put("two", b"two", Some(b"clip"));
        let img = lib.src.join("two.heic");
        let vid = lib.src.join("two.mp4");
        fs::rename(&b.source_path, &img).unwrap();
        fs::rename(b.video_path.as_ref().unwrap(), &vid).unwrap();
        b.source_path = img.to_string_lossy().into_owned();
        b.video_path = Some(vid.to_string_lossy().into_owned());
        b.revision = scanner::revision(&img, Some(&vid)).unwrap();
        assert_eq!(lib.export(&[a, b.clone()]).copied_files, 4);
        let second = lib.output("Lpo-20240203123456-02.heic");
        assert_eq!(fs::read(&second).unwrap(), b"two");
        fs::remove_file(&second).unwrap();
        assert_eq!(lib.export(&[b]).copied_files, 1);
        assert!(second.exists());
        assert!(!lib.output("Lpo-20240203123456-01.mp4").exists());
    }

    #[test]
    fn competing_movie_or_other_format_blocks_the_whole_group_before_commit() {
        for ext in ["mov", "mp4", "heic"] {
            let lib = Library::new();
            let f = lib.put("live", b"primary", Some(b"paired"));
            let members = [
                Member::read(Path::new(&f.source_path), &lib.src).unwrap(),
                Member::read(Path::new(f.video_path.as_ref().unwrap()), &lib.src).unwrap(),
            ];
            let mut batch = Batch::default();
            let plan = batch
                .plan(&members, &f, &parse_time(&f).unwrap(), &lib.dst, &lib.opts)
                .unwrap();
            let _staged: Vec<_> = members.iter().map(|m| m.stage(&lib.dst).unwrap()).collect();
            let other = plan[0].dst.with_extension(ext);
            fs::write(&other, b"concurrent").unwrap();
            assert!(check_group(&members, &plan, true).is_err());
            assert!(!plan[0].dst.exists());
            assert_eq!(fs::read(other).unwrap(), b"concurrent");
        }
    }

    #[test]
    fn a_vanished_previous_copy_cannot_justify_skipping_a_duplicate() {
        let lib = Library::new();
        let a = lib.put("a", b"duplicate", None);
        let b = lib.put("b", b"duplicate", None);
        let mut batch = Batch::default();
        batch.one(&a, &lib.opts, &lib.src, &lib.dst).unwrap();
        fs::remove_file(lib.output("Img-20240203123456-01.jpg")).unwrap();
        assert!(batch.one(&b, &lib.opts, &lib.src, &lib.dst).is_err());
    }

    #[test]
    #[cfg(windows)]
    fn existing_file_with_different_case_is_still_a_match() {
        let lib = Library::new();
        let file = lib.put("one", b"same", None);
        let target = lib.output("img-20240203123456-01.JPG");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, b"same").unwrap();
        let summary = lib.export(&[file]);
        assert_eq!(
            (
                summary.skipped_conflict,
                summary.copied_files,
                summary.skipped_error
            ),
            (1, 0, 0)
        );
    }

    #[test]
    #[cfg(windows)]
    fn staged_files_are_reclaimed_on_forced_process_exit() {
        // Only write into a new child of the parent test's fresh sandbox.
        const MARKER: &str = "MUFFIN_TIDY_TEST_STAGE_DIR";
        if let Some(path) = std::env::var_os(MARKER) {
            let mut file = StagedFile::new(Path::new(&path)).unwrap();
            file.file.write_all(b"temporary media").unwrap();
            file.file.as_file().sync_all().unwrap();
            std::process::exit(if file.delete_pending { 73 } else { 74 });
        }
        let lib = Library::new();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "export::tests::staged_files_are_reclaimed_on_forced_process_exit",
            ])
            .env(MARKER, &lib.dst)
            .status()
            .unwrap();
        let mut entries = fs::read_dir(&lib.dst).unwrap();
        match status.code() {
            Some(73) => assert!(entries.next().is_none()),
            Some(74) => {
                // Fallback for volumes without FILE_DISPOSITION_INFO.
                let name = entries.next().unwrap().unwrap().file_name();
                let name = name.to_string_lossy();
                assert!(name.starts_with(".mtidy-") && name.ends_with(".partial"));
            }
            other => panic!("unexpected child exit: {other:?}"),
        }
    }

    #[test]
    fn exclusive_commit_does_not_overwrite_a_racing_writer() {
        let lib = Library::new();
        let file = lib.put("photo", b"original", None);
        let m = Member::read(Path::new(&file.source_path), &lib.src).unwrap();
        let staged = m.stage(&lib.dst).unwrap();
        let dest = lib.dst.join("photo.jpg");
        fs::write(&dest, b"existing").unwrap();
        assert!(staged.persist_noclobber(&dest).is_err());
        assert_eq!(fs::read(dest).unwrap(), b"existing");
    }
}
