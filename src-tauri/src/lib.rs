mod catalog;
mod export;
#[cfg(test)]
mod library_contract;
mod livephoto;
mod portable;
mod scanner;
mod stream;
mod thumb;
mod vision;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};
use tauri_plugin_fs::FsExt;

struct ScannedAsset {
    revision: String,
    kind: std::mem::Discriminant<scanner::MediaType>,
    capture_time: String,
    video: Option<String>,
}

#[derive(Default)]
struct MediaAccess {
    root_stamp: Option<String>,
    assets: HashMap<PathBuf, ScannedAsset>,
    root: PathBuf,
    members: HashMap<PathBuf, (bool, PathBuf)>, // 视频协议类型及对应的主文件
}

impl MediaAccess {
    fn from_scan(root: PathBuf, files: &[scanner::ScannedFile]) -> Self {
        let mut members = HashMap::new();
        let mut assets = HashMap::with_capacity(files.len());
        for f in files {
            assets.insert(
                PathBuf::from(&f.source_path),
                ScannedAsset {
                    revision: f.revision.clone(),
                    kind: std::mem::discriminant(&f.media_type),
                    capture_time: f.capture_time.clone(),
                    video: f.video_path.clone(),
                },
            );
            if let Some(video) = &f.video_path {
                members.insert(
                    PathBuf::from(video),
                    (video == &f.source_path, PathBuf::from(&f.source_path)),
                );
            } else if matches!(f.media_type, scanner::MediaType::Vdo) {
                members.insert(
                    PathBuf::from(&f.source_path),
                    (false, PathBuf::from(&f.source_path)),
                );
            }
        }
        Self {
            root_stamp: tidy_catalog::directory_identity(&root).ok().map(|v| v.1),
            root,
            members,
            assets,
        }
    }

    fn check_refresh(
        &self,
        root: &Path,
        failed: &std::collections::HashSet<PathBuf>,
    ) -> Result<(), String> {
        if failed.is_empty() || self.root != root {
            return Ok(());
        }
        // 文件或其上级目录不可读时，不能把已知实况的另一半悄悄改成单件。
        let inaccessible = |path: &Path| path.ancestors().any(|part| failed.contains(part));
        for (clip, (_, primary)) in &self.members {
            if clip != primary && (inaccessible(primary) || inaccessible(clip)) {
                return Err(format!(
                    "实况照片配对成员不可读，已保留上次清单。请检查并解锁后刷新：{}、{}",
                    primary.display(),
                    clip.display()
                ));
            }
        }
        Ok(())
    }

    fn permits_export(&self, root: &Path, items: &[export::ExportItem]) -> bool {
        self.root == root
            && items.iter().all(|item| {
                self.assets
                    .get(Path::new(&item.source_path))
                    .is_some_and(|asset| {
                        asset.kind == std::mem::discriminant(&item.media_type)
                            && asset.revision == item.revision
                            && asset.capture_time == item.capture_time
                            && asset.video == item.video_path
                    })
            })
    }

    fn snapshot(&self, path: &Path, video_mode: Option<bool>) -> Option<MediaSnapshot> {
        let primary = match video_mode {
            None => path,
            Some(embedded) => {
                let (allowed, primary) = self.members.get(path)?;
                if embedded != *allowed {
                    return None;
                }
                primary.as_path()
            }
        };
        let asset = self.assets.get(primary)?;
        if !primary.starts_with(&self.root) || !path.starts_with(&self.root) {
            return None;
        }
        Some(MediaSnapshot {
            primary: primary.to_owned(),
            video: asset.video.as_deref().map(PathBuf::from),
            revision: asset.revision.clone(),
        })
    }
}

// 不持有工作集的锁进行磁盘读取。配对素材的主图与视频共享版本。
#[derive(PartialEq)]
struct MediaSnapshot {
    primary: PathBuf,
    video: Option<PathBuf>,
    revision: String,
}

impl MediaSnapshot {
    fn unchanged(&self) -> bool {
        export::is_direct_path(&self.primary)
            && self
                .video
                .as_deref()
                .is_none_or(|p| p == self.primary || export::is_direct_path(p))
            && scanner::revision(&self.primary, self.video.as_deref())
                .is_ok_and(|v| v == self.revision)
    }

    fn still_authorized(&self) -> bool {
        self.unchanged()
            && MEDIA
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .current
                .snapshot(&self.primary, None)
                .as_ref()
                == Some(self)
    }
}

// 只有前端完整接收并映射全部批次后才切换授权。取消刷新时旧工作集仍可用。
#[derive(Default)]
struct ScanRegistry {
    current: MediaAccess,
    committed: Option<u64>,
    pending: Option<(u64, MediaAccess)>,
}

impl ScanRegistry {
    fn commit(&mut self, generation: u64) -> Result<(), String> {
        if self.pending.as_ref().map(|(id, _)| *id) != Some(generation) {
            return Err("扫描结果已失效，请重新扫描".into());
        }
        if let Some((_, access)) = self.pending.take() {
            self.current = access;
            self.committed = Some(generation);
        }
        Ok(())
    }
}

static MEDIA: LazyLock<RwLock<ScanRegistry>> = LazyLock::new(Default::default);
static LAST_EXPORT: RwLock<Option<(PathBuf, Option<PathBuf>)>> = RwLock::new(None);

fn current_media(path: &Path, video_mode: Option<bool>) -> Option<MediaSnapshot> {
    let allowed = MEDIA
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .current
        .snapshot(path, video_mode);
    allowed.filter(MediaSnapshot::unchanged)
}

fn read_image(path: &Path, preview: bool) -> Result<String, String> {
    const EXPIRED: &str = "媒体已变化或不在当前扫描范围，请刷新后重试";
    let snapshot = current_media(path, None).ok_or(EXPIRED)?;
    let bytes = if preview {
        thumb::get_preview(path)
    } else {
        thumb::get_thumb(path)
    }
    .map_err(|e| e.to_string())?;
    if !snapshot.still_authorized() {
        return Err(EXPIRED.into());
    }
    Ok(base64_jpeg(bytes))
}

// ─────────────────────────── Tauri commands ─────────────────────────────────

static SCAN_GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, serde::Serialize)]
struct ScanBatch {
    files: Vec<scanner::ScannedFile>,
    total: usize,
    done: bool,
    warnings: Vec<String>,
}

#[tauri::command]
async fn scan_directory(
    app: tauri::AppHandle,
    path: String,
    on_progress: tauri::ipc::Channel<scanner::ScanProgress>,
    on_files: tauri::ipc::Channel<ScanBatch>,
) -> Result<u64, String> {
    let generation = {
        let mut registry = MEDIA.write().unwrap_or_else(|e| e.into_inner());
        registry.pending = None;
        SCAN_GENERATION.fetch_add(1, Ordering::SeqCst) + 1
    };
    tauri::async_runtime::spawn_blocking(move || {
        let root = dunce::canonicalize(&path).map_err(|e| e.to_string())?;
        if !app.fs_scope().is_allowed(&root) && !portable::is_completed_session(&root) {
            return Err("请通过目录选择器打开源目录".into());
        }
        let initial_stamp = tidy_catalog::directory_identity(&root).ok();
        let scanner::ScanOutput {
            files,
            mut warnings,
            unreadable,
        } = scanner::scan_with_warnings(
            &root,
            || SCAN_GENERATION.load(Ordering::Relaxed) != generation,
            |progress| {
                let _ = on_progress.send(progress);
            },
        )
        .map_err(|e| e.to_string())?;
        MEDIA
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .current
            .check_refresh(&root, &unreadable)?;
        // Bound each JSON payload; never serialize the entire library into one UI message.
        let media = MediaAccess::from_scan(root, &files);
        if initial_stamp.map(|p| p.1) != media.root_stamp {
            return Err("来源目录已变化，请重新扫描".into());
        }
        let total = files.len();
        let mut files = files.into_iter();
        loop {
            if SCAN_GENERATION.load(Ordering::Relaxed) != generation {
                return Err("scan cancelled".into());
            }
            let batch = files.by_ref().take(256).collect();
            let done = files.len() == 0;
            let warnings = if done {
                std::mem::take(&mut warnings)
            } else {
                vec![]
            };
            on_files
                .send(ScanBatch {
                    files: batch,
                    total,
                    done,
                    warnings,
                })
                .map_err(|e| e.to_string())?;
            if done {
                let mut access = MEDIA.write().unwrap_or_else(|e| e.into_inner());
                if SCAN_GENERATION.load(Ordering::SeqCst) != generation {
                    return Err("scan cancelled".into());
                }
                access.pending = Some((generation, media));
                return Ok(generation);
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn commit_scan(generation: u64) -> Result<(), String> {
    MEDIA
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .commit(generation)
}

#[tauri::command]
fn cancel_scan(reset: Option<bool>) {
    let mut registry = MEDIA.write().unwrap_or_else(|e| e.into_inner());
    SCAN_GENERATION.fetch_add(1, Ordering::SeqCst);
    registry.pending = None;
    if reset == Some(true) {
        registry.current = MediaAccess::default();
        registry.committed = None;
    }
}

#[derive(Clone, serde::Serialize)]
struct PreloadProgress {
    done: usize,
    total: usize,
}

/// 扫描完成后受控预热缩略图缓存：仅 2 线程并发（避免瞬时压满 CPU/内存），
/// 每 100ms 或全部完成时通过 Channel 上报进度，避免缓存命中时刷满 IPC。
#[tauri::command]
async fn preload_thumbnails(
    paths: Vec<String>,
    on_progress: tauri::ipc::Channel<PreloadProgress>,
) -> Result<(), String> {
    let total = paths.len();
    let generation = SCAN_GENERATION.load(Ordering::Relaxed);
    if total == 0 {
        let _ = on_progress.send(PreloadProgress { done: 0, total: 0 });
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || {
        // 计数和发送共用一把锁，两个工作线程也不会发送倒序进度。
        let progress = std::sync::Mutex::new((0usize, std::time::Instant::now()));
        // Do not run permit holders as Rayon tasks. A nested JPEG decode
        // can yield to another preload, which then waits on its own permit.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let preload = || -> Result<(), String> {
            while let Some(p) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                if SCAN_GENERATION.load(Ordering::Relaxed) != generation {
                    return Ok(());
                }
                let Some(permit) = ImagePermit::background_while(|| {
                    SCAN_GENERATION.load(Ordering::Relaxed) == generation
                }) else {
                    return Ok(());
                };
                // 等待并发名额期间也可能已经取消或切换了目录。
                if SCAN_GENERATION.load(Ordering::Relaxed) != generation {
                    return Ok(());
                }
                let path = Path::new(p);
                if current_media(path, None).is_some() {
                    let _ = thumb::preload_thumb(path);
                }
                drop(permit);
                if SCAN_GENERATION.load(Ordering::Relaxed) != generation {
                    return Ok(());
                }
                let mut progress = progress.lock().unwrap_or_else(|e| e.into_inner());
                progress.0 += 1;
                if progress.0 == total
                    || progress.1.elapsed() >= std::time::Duration::from_millis(100)
                {
                    let _ = on_progress.send(PreloadProgress {
                        done: progress.0,
                        total,
                    });
                    progress.1 = std::time::Instant::now();
                }
            }
            Ok(())
        };
        std::thread::scope(|scope| -> Result<(), String> {
            let worker = std::thread::Builder::new().spawn_scoped(scope, preload);
            let result = preload();
            if let Ok(worker) = worker {
                worker.join().map_err(|_| "预热线程已退出".to_string())??;
            }
            result
        })?;
        if generation != SCAN_GENERATION.load(Ordering::Relaxed) {
            return Err("预热已取消".to_string());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

// 限制大图解码的并发数；等待发生在 blocking 线程，不阻塞窗口事件循环。
#[derive(Default)]
struct ImageJobs {
    active: usize,
    previews: usize,
    queued_previews: usize,
    queued_background: VecDeque<u64>,
    next_ticket: u64,
    consecutive_previews: usize,
    last_preview: Option<Instant>,
    model_gap_used: Option<Instant>,
}
impl ImageJobs {
    const QUIET: Duration = Duration::from_millis(90);
    const MODEL_INTERVAL: Duration = Duration::from_millis(320);
    const MAX_DEFER: Duration = Duration::from_secs(1);
    const CANCEL_POLL: Duration = Duration::from_millis(40);
    const PREVIEW_BURST: usize = 16;

    fn quiet_in(&self, now: Instant) -> Duration {
        self.last_preview.map_or(Duration::ZERO, |t| {
            Self::QUIET.saturating_sub(now.saturating_duration_since(t))
        })
    }

    fn can_run(&self, foreground: bool) -> bool {
        self.can_run_at(foreground, Instant::now())
    }

    fn can_run_at(&self, foreground: bool, now: Instant) -> bool {
        // While browsing, one decoder stays available for the next click.
        // A background job already running counts towards fairness, so it
        // must not block a preview from taking the other slot.
        if self.active >= 2 {
            return false;
        }
        if self.active > self.previews && (self.preview_pending() || !self.quiet_in(now).is_zero())
        {
            return foreground;
        }
        // Prioritize clicks, but let an already queued background job take
        // one slot after a run of previews even on a continuous scroll.
        let background_due =
            !self.queued_background.is_empty() && self.consecutive_previews >= Self::PREVIEW_BURST;
        if foreground {
            !background_due
        } else {
            self.queued_previews == 0 || background_due
        }
    }

    fn enqueue_background(&mut self) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket = ticket.wrapping_add(1);
        self.queued_background.push_back(ticket);
        ticket
    }

    fn background_turn(&self, ticket: u64) -> bool {
        self.queued_background.front() == Some(&ticket) && self.can_run(false)
    }

    fn cancel_background(&mut self, ticket: u64) {
        self.queued_background.retain(|&t| t != ticket);
        if self.queued_background.is_empty() {
            self.consecutive_previews = 0;
        }
    }

    // No permit is held during the wait. Cache reads can start as soon as
    // previews drain. For heavier work, dispatch on a *new* completion after
    // the minimum interval, not on a timer partway through the next UI gap.
    // Only one of tensor preparation and inference can consume that gap.
    fn defer_for_preview(&mut self, since: Instant, now: Instant, model: bool) -> Option<Duration> {
        let remaining = Self::MAX_DEFER.saturating_sub(now.saturating_duration_since(since));
        if remaining.is_zero() {
            // Even an unbroken preview queue must let the producer enter
            // the fair decoder queue. This does not grant a decoder slot.
            return None;
        }
        if self.preview_pending() {
            return Some(remaining);
        }
        let quiet_in = self.quiet_in(now);
        if !model || quiet_in.is_zero() {
            return None;
        }
        if self.model_gap_used != self.last_preview
            && self.last_preview?.saturating_duration_since(since) >= Self::MODEL_INTERVAL
        {
            self.model_gap_used = self.last_preview;
            return None;
        }
        Some(remaining.min(quiet_in))
    }

    fn wake_next(&self) {
        if self.queued_previews > 0 && self.can_run(true) {
            PREVIEW_READY.notify_one();
        } else if !self.queued_background.is_empty() && self.can_run(false) {
            // Condvars do not promise FIFO notification. Only the first
            // ticket can take the slot, even if a preloader immediately retries.
            BACKGROUND_READY.notify_all();
        }
    }

    fn preview_pending(&self) -> bool {
        self.previews != 0 || self.queued_previews != 0
    }
}
static IMAGE_JOBS: std::sync::LazyLock<std::sync::Mutex<ImageJobs>> =
    std::sync::LazyLock::new(Default::default);
static PREVIEW_READY: std::sync::Condvar = std::sync::Condvar::new();
static BACKGROUND_READY: std::sync::Condvar = std::sync::Condvar::new();
static PREVIEWS_DRAINED: std::sync::Condvar = std::sync::Condvar::new();

// Remove a cancelled ticket even if a callback unwinds while it is at the head.
#[derive(Default)]
struct PendingDecode(Option<u64>);
impl Drop for PendingDecode {
    fn drop(&mut self) {
        if let Some(ticket) = self.0 {
            let mut jobs = IMAGE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
            jobs.cancel_background(ticket);
            jobs.wake_next();
        }
    }
}

struct ImagePermit {
    foreground: bool,
}
impl ImagePermit {
    fn acquire() -> Self {
        let mut jobs = IMAGE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
        jobs.queued_previews += 1;
        while !jobs.can_run(true) {
            jobs = PREVIEW_READY.wait(jobs).unwrap_or_else(|e| e.into_inner());
        }
        jobs.queued_previews -= 1;
        jobs.previews += 1;
        if !jobs.queued_background.is_empty() {
            jobs.consecutive_previews =
                (jobs.consecutive_previews + 1).min(ImageJobs::PREVIEW_BURST);
        }
        jobs.active += 1;
        // Both slots may have been returned before the last waiter woke up.
        jobs.wake_next();
        Self { foreground: true }
    }
    #[cfg(test)]
    fn background() -> Self {
        Self::background_while(|| true).unwrap()
    }
    fn background_while(live: impl Fn() -> bool) -> Option<Self> {
        if !live() {
            return None;
        }
        // On unwinding drop the queue lock before the ticket guard.
        let mut pending = PendingDecode::default();
        let mut jobs = IMAGE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
        if !jobs.queued_background.is_empty() || !jobs.can_run(false) {
            let ticket = jobs.enqueue_background();
            pending.0 = Some(ticket);
            while !jobs.background_turn(ticket) {
                drop(
                    BACKGROUND_READY
                        .wait_timeout(jobs, ImageJobs::CANCEL_POLL)
                        .unwrap_or_else(|e| e.into_inner()),
                );
                // Cancellation may take its own gate. Never call it under the queue lock.
                if !live() {
                    return None;
                }
                jobs = IMAGE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
            }
            jobs.queued_background.pop_front();
            pending.0 = None;
        }
        jobs.consecutive_previews = 0;
        jobs.active += 1;
        jobs.wake_next();
        drop(jobs);
        let permit = Self { foreground: false };
        live().then_some(permit)
    }
}
impl Drop for ImagePermit {
    fn drop(&mut self) {
        let mut jobs = IMAGE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
        if self.foreground {
            jobs.previews -= 1;
            jobs.last_preview = Some(Instant::now());
            if !jobs.preview_pending() {
                PREVIEWS_DRAINED.notify_all();
            }
        }
        jobs.active -= 1;
        jobs.wake_next();
    }
}

#[test]
fn cancellation_leaves_the_queue_even_if_both_decoders_stay_busy() {
    let first = ImagePermit::acquire();
    let second = ImagePermit::acquire();
    let polls = std::cell::Cell::new(0);
    assert!(ImagePermit::background_while(|| {
        polls.set(polls.get() + 1);
        polls.get() == 1
    })
    .is_none());
    assert_eq!(polls.get(), 2);
    drop((first, second));
    assert!(ImagePermit::background_while(|| true).is_some());
}

#[test]
fn pending_previews_take_the_next_free_decode_slot() {
    let mut jobs = ImageJobs {
        active: 2,
        queued_previews: 1,
        ..Default::default()
    };
    assert!(!jobs.can_run(true));
    jobs.active -= 1;
    assert!(jobs.preview_pending() && jobs.can_run(true));
    assert!(!jobs.can_run(false));
    let ticket = jobs.enqueue_background();
    jobs.consecutive_previews = 16;
    // A running background decode already takes one slot. If both active
    // decodes were previews instead, the next free slot goes to background.
    assert!(jobs.can_run(true) && !jobs.can_run(false));
    jobs.previews = 1;
    assert!(!jobs.can_run(true) && jobs.can_run(false));
    jobs.cancel_background(ticket);
    jobs.queued_previews = 0;
    assert!(jobs.preview_pending() && jobs.can_run(false));
    jobs.previews = 0;
    assert!(!jobs.preview_pending());
}

#[test]
fn browsing_reserves_a_decoder_until_the_quiet_period_ends() {
    let now = Instant::now();
    let mut jobs = ImageJobs {
        active: 1,
        last_preview: Some(now),
        ..Default::default()
    };
    assert!(jobs.can_run_at(true, now));
    assert!(!jobs.can_run_at(false, now));
    assert!(jobs.can_run_at(false, now + ImageJobs::QUIET));
    jobs.active = 2;
    assert!(!jobs.can_run_at(true, now + ImageJobs::QUIET));
    assert!(!jobs.can_run_at(false, now + ImageJobs::QUIET));
}

#[test]
fn background_decoders_cannot_barge_or_leave_cancelled_tickets() {
    let mut jobs = ImageJobs {
        active: 1,
        previews: 1,
        queued_previews: 1,
        consecutive_previews: ImageJobs::PREVIEW_BURST,
        ..Default::default()
    };
    let stale = jobs.enqueue_background();
    let model = jobs.enqueue_background();
    let preload = jobs.enqueue_background();
    assert!(jobs.background_turn(stale));
    assert!(!jobs.background_turn(model));
    jobs.cancel_background(stale);
    assert!(jobs.background_turn(model));
    assert!(!jobs.background_turn(preload));
    jobs.cancel_background(preload);
    assert!(jobs.background_turn(model));
    jobs.cancel_background(model);
    assert!(jobs.can_run(true));
    assert_eq!(jobs.consecutive_previews, 0);
}

#[test]
fn preview_gaps_stagger_model_stages_without_delaying_cache_or_idle_work() {
    let start = Instant::now();
    let mut jobs = ImageJobs::default();
    assert_eq!(jobs.defer_for_preview(start, start, true), None);
    let due = start + ImageJobs::MODEL_INTERVAL;
    jobs.last_preview = Some(due - Duration::from_millis(5));
    assert_eq!(jobs.defer_for_preview(start, due, false), None);
    assert!(jobs.defer_for_preview(start, due, true).is_some());
    let fresh = due + Duration::from_millis(10);
    jobs.last_preview = Some(fresh);
    assert_eq!(jobs.defer_for_preview(start, fresh, true), None);
    assert_eq!(
        jobs.defer_for_preview(start, fresh, true),
        Some(ImageJobs::QUIET)
    );
    let next = fresh + Duration::from_millis(25);
    jobs.last_preview = Some(next);
    assert_eq!(jobs.defer_for_preview(start, next, true), None);
    let quiet = next + ImageJobs::QUIET;
    assert_eq!(jobs.defer_for_preview(quiet, quiet, true), None);
}

#[test]
fn preview_queue_cannot_starve_a_model_batch_or_bypass_decoder_capacity() {
    let mut jobs = ImageJobs {
        active: 2,
        previews: 2,
        queued_previews: 1,
        ..Default::default()
    };
    let start = Instant::now();
    let end = start + ImageJobs::MAX_DEFER;
    for model in [false, true] {
        let tick = Duration::from_millis(1);
        assert_eq!(jobs.defer_for_preview(start, end - tick, model), Some(tick));
        assert_eq!(jobs.defer_for_preview(start, end, model), None);
        assert!(!jobs.can_run_at(false, end));
    }
}

#[test]
fn continuous_preview_gaps_admit_full_batches_in_every_round() {
    // Reproduce alternating 100-frame rounds on a virtual clock. Leave
    // 16ms between 9ms previews, spend 24ms per tensor and 40ms in inference.
    // This mirrors the sequential app path (no overlap between the stages).
    for batch in [1, 4] {
        let mut now = Instant::now();
        let mut jobs = ImageJobs::default();
        for _ in 0..3 {
            let mut ready = now;
            let end = now + Duration::from_millis(2500);
            let mut prepared = 0;
            let mut completed = 0;
            for _ in 0..100 {
                now += Duration::from_millis(25);
                jobs.last_preview = Some(now);
                if ready > now || jobs.defer_for_preview(ready, now, true).is_some() {
                    continue;
                }
                if prepared < batch {
                    assert!(jobs.can_run_at(false, now));
                    prepared += 1;
                    ready = now + Duration::from_millis(24);
                } else {
                    prepared = 0;
                    ready = now + Duration::from_millis(40);
                    if ready <= end {
                        completed += batch;
                    }
                }
            }
            assert!(completed >= batch);
            now += Duration::from_millis(2500);
            jobs.last_preview = Some(now);
        }
    }
}

#[tauri::command]
async fn get_thumbnail(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = ImagePermit::acquire();
        read_image(Path::new(&path), false)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_preview(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = ImagePermit::acquire();
        read_image(Path::new(&path), true)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 导出（复制整理）筛选保留的媒体文件到目标目录。
/// I/O 密集 → spawn_blocking；进度经 Channel 回传。安全校验在 export::run 内部强制执行。
#[tauri::command]
async fn export_files(
    app: tauri::AppHandle,
    items: Vec<export::ExportItem>,
    options: export::ExportOptions,
    on_progress: tauri::ipc::Channel<export::ExportProgress>,
) -> Result<export::ExportSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        static EXPORTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = match EXPORTING.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err("已有进行中的导出任务".into()),
        };
        let (target, source) =
            export::validate_target(Path::new(&options.target), Path::new(&options.source_dir))
                .map_err(|e| format!("{e:#}"))?;
        if !MEDIA
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .current
            .permits_export(&source, &items)
        {
            return Err("文件清单与当前扫描不一致，请刷新后重试".into());
        }
        let options = export::ExportOptions {
            source_dir: source.to_str().ok_or("无效源目录")?.into(),
            target: target.to_str().ok_or("无效目标目录")?.into(),
            ..options
        };
        if !app.fs_scope().is_allowed(&target) {
            return Err("请重新选择导出目录".into());
        }
        let summary = export::run(&items, &options, |progress| {
            let _ = on_progress.send(progress);
        })
        .map_err(|e| format!("{e:#}"))?;
        if !options.dry_run {
            *LAST_EXPORT.write().unwrap_or_else(|e| e.into_inner()) =
                Some((target, summary.log_path.as_deref().map(PathBuf::from)));
        }
        Ok(summary)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn checked_output(path: &str, log: bool) -> Result<PathBuf, String> {
    let real = dunce::canonicalize(path).map_err(|e| e.to_string())?;
    let latest = LAST_EXPORT.read().unwrap_or_else(|e| e.into_inner());
    let allowed = latest
        .as_ref()
        .and_then(|(dir, log_file)| if log { log_file.as_ref() } else { Some(dir) });
    if !allowed.is_some_and(|p| export::path_key(p) == export::path_key(&real))
        || (log && !real.is_file())
        || (!log && !real.is_dir())
    {
        return Err("只能打开本次导出的目录或日志".into());
    }
    Ok(real)
}

#[tauri::command]
fn reveal_path(path: String) -> Result<(), String> {
    let path = checked_output(&path, false)?;
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("explorer");
        cmd.creation_flags(0x08000000);
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_path_default<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    path: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let log = checked_output(&path, true)?;
    app.opener()
        .open_path(log.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn pd_supported() -> bool {
    cfg!(windows)
}

fn base64_jpeg(bytes: Vec<u8>) -> String {
    use base64::Engine;
    format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    )
}

// ─────────────────────────── Entry point ────────────────────────────────────

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    if vision::frames::run_worker_if_requested() {
        return;
    }
    tauri::Builder::default()
        .setup(|app| {
            catalog::start_scheduler(app.handle().clone());
            catalog::review::start_sweeper();
            Ok(())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .register_asynchronous_uri_scheme_protocol("mtidy-mphoto", |_, req, res| {
            stream::serve(req, true, res)
        })
        .register_asynchronous_uri_scheme_protocol("mtidy-video", |_, req, res| {
            stream::serve(req, false, res)
        })
        .on_page_load(|_, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                catalog::review::webview_gone();
            }
        })
        .on_window_event(|_, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                catalog::review::webview_gone();
            }
        })
        .register_asynchronous_uri_scheme_protocol("mtidy-review", |_, req, res| {
            catalog::review::serve(req, res)
        })
        .register_asynchronous_uri_scheme_protocol("mtidy-catalog", |_, req, res| {
            catalog::motion::serve(req, res)
        })
        .invoke_handler(tauri::generate_handler![
            catalog::catalog_call,
            catalog::catalog_cancel,
            scan_directory,
            commit_scan,
            cancel_scan,
            preload_thumbnails,
            get_thumbnail,
            get_preview,
            export_files,
            reveal_path,
            open_path_default,
            pd_supported,
            portable::pd_browse,
            portable::pd_import,
            portable::pd_cancel_import,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod access_tests {
    use super::*;

    #[test]
    fn a_cancelled_or_late_delivery_does_not_replace_the_working_set() {
        let make_access = |name| MediaAccess {
            root: PathBuf::from(name),
            ..Default::default()
        };
        let mut registry = ScanRegistry {
            current: make_access("first"),
            committed: Some(1),
            pending: Some((2, make_access("second"))),
        };
        assert!(registry.commit(1).is_err());
        assert_eq!(registry.current.root, Path::new("first"));
        registry.pending = None;
        assert!(registry.commit(2).is_err());
        assert_eq!(registry.current.root, Path::new("first"));
        registry.pending = Some((3, make_access("last")));
        registry.commit(3).unwrap();
        assert!(registry.commit(3).is_err());
        assert_eq!(registry.current.root, Path::new("last"));
    }

    #[test]
    fn a_read_failure_must_not_turn_a_known_pair_into_two_exportable_singles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let image = root.join("image.jpg");
        let clip = root.join("movies/image.mov");
        let mut access = MediaAccess {
            root: root.to_owned(),
            ..Default::default()
        };
        access.members.insert(clip.clone(), (false, image.clone()));
        for failure in [image, clip, root.join("movies")] {
            assert!(access.check_refresh(root, &[failure].into()).is_err());
        }
        assert!(access
            .check_refresh(root, &[root.join("unrelated")].into())
            .is_ok());
        assert!(access.check_refresh(root, &Default::default()).is_ok());
    }

    #[test]
    fn changing_one_member_invalidates_both_photo_and_video_access() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let image = root.join("image.jpg");
        let video = root.join("image.mov");
        std::fs::write(&image, b"image").unwrap();
        let mut files = scanner::scan_with_warnings(&root, || false, |_| {})
            .unwrap()
            .files;
        std::fs::write(&video, b"motion").unwrap();
        files[0].media_type = scanner::MediaType::Lpo;
        files[0].video_path = Some(video.to_string_lossy().into_owned());
        files[0].revision = scanner::revision(&image, Some(&video)).unwrap();
        let access = MediaAccess::from_scan(root, &files);
        let still = access.snapshot(&image, None).unwrap();
        let clip = access.snapshot(&video, Some(false)).unwrap();
        assert!(still.unchanged() && clip.unchanged());
        assert!(access.snapshot(&video, Some(true)).is_none());
        std::fs::write(&video, b"new movie").unwrap();
        assert!(!still.unchanged() && !clip.unchanged());
    }

    #[test]
    fn only_scanned_assets_and_original_pairings_are_authorized() {
        let fixture = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(fixture.path()).unwrap();
        let path = root.join("sample.jpg");
        std::fs::write(&path, b"fixture").unwrap();
        let files = scanner::scan_with_warnings(&root, || false, |_| {})
            .unwrap()
            .files;
        let access = MediaAccess::from_scan(root.clone(), &files);
        let extra = root.join("other.jpg");
        std::fs::write(&extra, b"new").unwrap();
        assert!(access.snapshot(&path, None).unwrap().unchanged());
        assert!(access.snapshot(&extra, None).is_none());
        let f = &files[0];
        let mut item = export::ExportItem {
            source_path: f.source_path.clone(),
            media_type: f.media_type.clone(),
            revision: f.revision.clone(),
            capture_time: f.capture_time.clone(),
            video_path: None,
        };
        assert!(access.permits_export(&root, &[item.clone()]));
        assert!(!access.permits_export(root.parent().unwrap(), &[item.clone()]));
        item.revision.clear();
        assert!(!access.permits_export(&root, &[item.clone()]));
        item.revision.clone_from(&f.revision);
        item.video_path = Some(extra.to_string_lossy().into_owned());
        assert!(!access.permits_export(&root, &[item]));
    }
}
