//! 按逻辑媒体分组导出。目标文件经过校验后才以排他方式落位。
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use tidy_core::{
    copy::{execute_copy, unchanged_copy},
    paths::independent,
    plan::{Member, Naming, Options, Placement, Planner},
    staging::{hash_reader, outside_libraries},
    CopyOutcome, Policy,
};

use crate::scanner::{self, MediaType};
pub(crate) use tidy_core::paths::{is_direct_path, path_key};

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

pub fn validate_target(target: &Path, source_dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let target = directory(target)?;
    let source = directory(source_dir)?;
    ensure!(
        independent(&target, &source),
        "目标目录和源目录必须彼此独立"
    );
    outside_libraries(&target)?;
    Ok((target, source))
}

// 年月子目录可能已被设置为目录联接。计划阶段只读，实写前逐层复查。
fn output_dir(
    root: &Path,
    time: &DateTime<Local>,
    organize: bool,
    create: bool,
) -> Result<PathBuf> {
    ensure!(is_direct_path(root) && root.is_dir(), "目标目录已变化");
    let mut dir = root.to_owned();
    if organize {
        let year = time.format("%Y").to_string();
        let month = time.format("%m").to_string();
        // A normal export target can itself contain an unrelated library or
        // snapshot. Check the entire path before creating even one directory.
        outside_libraries(&root.join(&year).join(&month))?;
        for component in [year, month] {
            dir.push(component);
            match fs::symlink_metadata(&dir) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if !create {
                        continue;
                    }
                    let parent = dir.parent().context("缺少输出目录")?;
                    ensure!(is_direct_path(parent) && parent.is_dir(), "目标目录已变化");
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
    } else {
        outside_libraries(root)?;
    }
    Ok(dir)
}

fn read_member<'a>(src: &'a Path, source_root: &Path) -> Result<Member<'a>> {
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
    let hash = hash_reader(&mut (&mut file).take(bytes.saturating_add(1)))?;
    ensure!(
        file.stream_position()? == bytes,
        "读取时源文件已变化：{}",
        src.display()
    );
    Ok(Member { src, hash, bytes })
}

enum Outcome {
    Exported,
    Duplicate,
    Existing,
}

#[derive(Default)]
struct Batch {
    seen: HashMap<Vec<[u8; 32]>, Vec<PathBuf>>,
    planner: Planner,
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
        let naming = if opts.organize_by_date {
            Naming::Archive(&item.media_type, ts)
        } else {
            Naming::Flat
        };
        self.planner.plan_copy(
            dir,
            members,
            Options {
                policy: Policy::Workspace023,
                naming,
                compare: opts.dedup,
            },
        )
    }

    fn one(
        &mut self,
        item: &ExportItem,
        opts: &ExportOptions,
        source: &Path,
        target: &Path,
    ) -> Result<Outcome> {
        self.one_checked(item, opts, source, target, || {})
    }

    fn one_checked(
        &mut self,
        item: &ExportItem,
        opts: &ExportOptions,
        source: &Path,
        target: &Path,
        mut checkpoint: impl FnMut(),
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
        let mut members = vec![read_member(src, source)?];
        if let Some(path) = video.filter(|p| *p != src) {
            members.push(
                read_member(path, source)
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
        let dir = output_dir(target, &ts, opts.organize_by_date, false)?;
        let result = (|| -> Result<Vec<Placement>> {
            let plan = self.plan(&members, item, &ts, &dir, opts)?;
            if !opts.dry_run {
                verify()?;
                output_dir(target, &ts, opts.organize_by_date, true)?;
            }
            execute_copy(
                &members,
                &plan,
                video.is_some(),
                opts.dry_run,
                || {
                    // A library or snapshot may have appeared while staging
                    // a large video or rechecking an existing companion.
                    checkpoint();
                    verify()?;
                    outside_libraries(&dir)
                },
                |index, outcome| {
                    // A later member can fail after a successful physical copy.
                    if matches!(outcome, CopyOutcome::Planned | CopyOutcome::Copied) {
                        self.summary.copied_files += 1;
                    }
                    if outcome == CopyOutcome::Copied {
                        self.log.push(format!(
                            "[导出] {} -> {}",
                            members[index].src.display(),
                            plan[index].dst.display()
                        ));
                    }
                },
            )?;
            self.planner.record(&members, &plan)?;
            Ok(plan)
        })();
        let plan = result.inspect_err(|_| {
            // Real writes may have partially succeeded. A failed preview must
            // keep reservations from all earlier, successful preview groups.
            if !opts.dry_run {
                self.planner.invalidate(&dir);
            }
        })?;
        if !opts.dry_run {
            for p in plan.iter().filter(|p| p.existing) {
                self.log.push(format!("[已有] {}", p.dst.display()));
            }
        }
        let copied = plan.iter().any(|p| !p.existing);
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
    outside_libraries(target)?;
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
    #[cfg(windows)]
    use tidy_core::staging::StagedFile;
    use tidy_core::{copy::check_group, staging::stage};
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
    fn workspace_export_does_not_modify_library_or_snapshot_subtrees() {
        for marker in [".muffin-root", "bootstrap.json"] {
            let mut lib = Library::new();
            let image = lib.put("image", b"picture", None);
            let year = lib.dst.join("2024");
            fs::create_dir(&year).unwrap();
            fs::write(year.join(marker), b"protected").unwrap();
            for dry_run in [true, false] {
                lib.opts.dry_run = dry_run;
                let summary = lib.export(std::slice::from_ref(&image));
                assert_eq!(summary.skipped_error, 1);
                assert_eq!(summary.copied_files, 0);
                assert!(!year.join("02").exists());
            }
            let inside = year.join("Originals");
            fs::create_dir(&inside).unwrap();
            lib.opts.target = inside.to_str().unwrap().into();
            lib.opts.organize_by_date = false;
            assert!(run(&[image], &lib.opts, |_| {}).is_err());
            assert!(fs::read_dir(inside).unwrap().next().is_none());
        }
    }
    #[test]
    #[cfg(windows)]
    fn failed_target_hash_does_not_merge_a_later_pair_into_a_reserved_single() {
        use std::os::windows::fs::OpenOptionsExt;

        let mut lib = Library::new();
        lib.opts.organize_by_date = false;
        for folder in ["one", "two"] {
            fs::create_dir(lib.src.join(folder)).unwrap();
        }
        let items = [
            lib.put("one/A", b"same", None),
            lib.put("blocked", b"busy", None),
            lib.put("two/A", b"same", Some(b"movie")),
        ];
        let occupied = lib.dst.join("blocked.jpg");
        fs::write(&occupied, b"busy").unwrap();
        let locked = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&occupied)
            .unwrap();
        lib.opts.dry_run = true;
        let preview = lib.export(&items);
        assert_eq!((preview.skipped_error, preview.copied_files), (1, 3));
        assert!(!lib.dst.join("A.jpg").exists());
        lib.opts.dry_run = false;
        let write = lib.export(&items);
        drop(locked);
        assert_eq!((write.skipped_error, write.copied_files), (1, 3));
        assert_eq!((write.exported_img, write.exported_lpo), (1, 1));
        assert_eq!(fs::read(&occupied).unwrap(), b"busy");
        assert_eq!(fs::read(lib.dst.join("A.jpg")).unwrap(), b"same");
        assert!(!lib.dst.join("A.mov").exists());
        assert_eq!(fs::read(lib.dst.join("A-02.jpg")).unwrap(), b"same");
        assert_eq!(fs::read(lib.dst.join("A-02.mov")).unwrap(), b"movie");
        let retry = lib.export(&items);
        assert_eq!(
            (
                retry.skipped_error,
                retry.copied_files,
                retry.skipped_conflict
            ),
            (0, 0, 3)
        );
    }

    #[test]
    fn destination_becoming_managed_during_staging_aborts_the_whole_pair() {
        for at in [2, 3] {
            let lib = Library::new();
            let item = lib.put("live", b"photo", Some(b"movie"));
            let marker = lib.dst.join("2024/.muffin-root");
            let mut checks = 0;
            let mut batch = Batch::default();
            let result = batch.one_checked(&item, &lib.opts, &lib.src, &lib.dst, || {
                checks += 1;
                if checks == at {
                    fs::write(&marker, b"managed").unwrap();
                }
            });
            assert!(result.is_err());
            assert_eq!(checks, at);
            assert_eq!(batch.summary.copied_files, 0);
            assert_eq!(fs::read(marker).unwrap(), b"managed");
            assert_eq!(fs::read_dir(lib.dst.join("2024/02")).unwrap().count(), 0);
        }
    }

    #[test]
    fn failed_plan_does_not_create_a_month_or_release_earlier_preview_slots() {
        let mut lib = Library::new();
        let first = lib.put("first", b"one", None);
        let mut invalid = lib.put("invalid", b"two", None);
        let extensionless = lib.src.join("invalid");
        fs::rename(&invalid.source_path, &extensionless).unwrap();
        invalid.source_path = extensionless.to_str().unwrap().into();
        invalid.revision = scanner::revision(&extensionless, None).unwrap();
        let real = lib.export(std::slice::from_ref(&invalid));
        assert_eq!((real.copied_files, real.skipped_error), (0, 1));
        assert!(!lib.dst.join("2024").exists());

        lib.opts.dry_run = true;
        let mut batch = Batch::default();
        batch.one(&first, &lib.opts, &lib.src, &lib.dst).unwrap();
        assert!(batch.one(&invalid, &lib.opts, &lib.src, &lib.dst).is_err());
        let next = lib.put("next", b"three", None);
        let member = read_member(Path::new(&next.source_path), &lib.src).unwrap();
        let dir = lib.dst.join("2024").join("02");
        let plan = batch
            .plan(
                &[member],
                &next,
                &parse_time(&next).unwrap(),
                &dir,
                &lib.opts,
            )
            .unwrap();
        assert_eq!(plan[0].dst, dir.join("Img-20240203123456-02.jpg"));
        assert!(!lib.dst.join("2024").exists());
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
                read_member(Path::new(&f.source_path), &lib.src).unwrap(),
                read_member(Path::new(f.video_path.as_ref().unwrap()), &lib.src).unwrap(),
            ];
            let mut batch = Batch::default();
            let plan = batch
                .plan(&members, &f, &parse_time(&f).unwrap(), &lib.dst, &lib.opts)
                .unwrap();
            let _staged: Vec<_> = members
                .iter()
                .map(|m| stage(m.src, &lib.dst, m.bytes, &m.hash).unwrap())
                .collect();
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
            file.as_file_mut().write_all(b"temporary media").unwrap();
            file.as_file_mut().sync_all().unwrap();
            std::process::exit(if file.is_delete_pending() { 73 } else { 74 });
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
        let m = read_member(Path::new(&file.source_path), &lib.src).unwrap();
        let staged = stage(m.src, &lib.dst, m.bytes, &m.hash).unwrap();
        let dest = lib.dst.join("photo.jpg");
        fs::write(&dest, b"existing").unwrap();
        assert!(staged.persist_noclobber(&dest).is_err());
        assert_eq!(fs::read(dest).unwrap(), b"existing");
    }
}
