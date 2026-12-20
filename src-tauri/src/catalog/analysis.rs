//! Interactive comparison and restartable local descriptor extraction.
use super::*;
use tidy_catalog::{
    analysis::{AnalysisEdit, Frame, Profile},
    decisions::Query,
};
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
static GPU: LazyLock<Mutex<Option<gpu::Gpu>>> = LazyLock::new(|| Mutex::new(gpu::Gpu::new().ok()));

fn backend(request: &Value) -> Result<(&'static str, Profile)> {
    match field(request, "profile")? {
        "cpu" => Ok(("cpu", Profile::default())),
        "gpu" => {
            #[cfg(windows)]
            if GPU.lock().is_ok_and(|g| g.is_some()) {
                return Ok((
                    "gpu",
                    Profile {
                        model_id: "d3d11-spatial-edges-v1".into(),
                        preprocessing_rev: "oriented-luma512-triangle64-v1".into(),
                    },
                ));
            }
            Ok(("cpu_fallback", Profile::default()))
        }
        _ => bail!("未知分析方式"),
    }
}

fn descriptor(img: &image::GrayImage, hardware: bool) -> Option<Vec<f32>> {
    if !hardware {
        return Some(Vec::new());
    }
    #[cfg(windows)]
    {
        let mut slot = GPU.lock().ok()?;
        if let Ok(out) = slot.as_mut()?.descriptor(img) {
            return Some(out);
        }
        *slot = None;
    }
    #[cfg(not(windows))]
    let _ = img;
    None
}

fn read_frame(path: &Path, hardware: bool) -> Result<Option<Frame>> {
    let _permit = ImagePermit::acquire();
    let Ok(src) = thumb::decode_original(path, 512) else {
        return Ok(None);
    };
    let img = if src.width().max(src.height()) > 512 {
        src.thumbnail(512, 512)
    } else {
        src
    }
    .into_luma8();
    let embedding = descriptor(&img, hardware).context("GPU 已断开")?;
    Ok(Some(Frame {
        width: img.width(),
        height: img.height(),
        luma: img.into_raw(),
        orientation: 1,
        device: crate::scanner::camera_label(path),
        embedding,
    }))
}

fn crop(req: &Value) -> Result<Value> {
    let (x, y, zoom): (f64, f64, f64) = (value(req, "x")?, value(req, "y")?, value(req, "zoom")?);
    ensure!(
        (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) && (1.0..=16.0).contains(&zoom),
        "比较范围无效"
    );
    let _permit = ImagePermit::acquire();
    let path = preview_path(&*state()?, req)?;
    let rev = crate::scanner::revision(&path, None)?;
    let mut src = thumb::decode_original(&path, (1600.0 * zoom) as u32)?;
    let window = |n: u32, c: f64| {
        let size = (f64::from(n) / zoom).round().max(1.0) as u32;
        let start = (f64::from(n) * c - f64::from(size) * 0.5)
            .round()
            .clamp(0.0, f64::from(n - size));
        (start as u32, size)
    };
    if zoom > 1.0 {
        let (left, w) = window(src.width(), x);
        let (top, h) = window(src.height(), y);
        src = src.crop(left, top, w, h);
    }
    let bytes = thumb::encode_resized(src, 1600)?;
    ensure!(
        preview_path(&*state()?, req)? == path && crate::scanner::revision(&path, None)? == rev,
        "原件已变化，请重新加载"
    );
    Ok(Value::String(base64_jpeg(bytes)))
}

fn update<T>(req: &Value, f: impl FnOnce(&mut Catalog) -> Result<T>) -> Result<T> {
    let mut registry = state()?;
    registry.session(req)?;
    f(&mut registry.current.as_mut().context("图库已关闭")?.catalog)
}

pub(super) fn handle(req: &Value, action: &str, emit: impl Fn(u64)) -> Result<Value> {
    let op = || field(req, "operation_id");
    if action == "analysis_crop" {
        return crop(req);
    }
    state()?.session(req)?;
    if action == "analysis_edit" {
        return update(req, |cat| {
            Ok(to_value(cat.review_analysis(op()?, &value(req, "edit")?)?)?)
        });
    }
    let (mut name, mut profile) = backend(req)?;
    if action == "analysis_train" {
        return update(req, |cat| {
            Ok(to_value(cat.train_analysis(
                op()?,
                value(req, "seq")?,
                &profile,
            )?)?)
        });
    }
    let query: Query = value(req, "query")?;
    if action == "analyze" {
        let control = Progress::begin(field(req, "session")?, op()?)?;
        let rows = update(req, |cat| {
            Ok(cat
                .matching(&query)?
                .into_iter()
                .map(|a| Revision {
                    asset_id: a.asset_id,
                    asset_rev: a.asset_rev,
                    decision_rev: a.decision_rev,
                })
                .collect::<Vec<_>>())
        })?;
        let mut last = None::<Instant>;
        let mut count = 0;
        while count < rows.len() && control.live() {
            if let Some(task) = update(req, |cat| cat.analysis_task(&rows[count], &profile))? {
                let frame = match read_frame(&task.path, name == "gpu") {
                    Ok(f) => f,
                    Err(_) if name == "gpu" => {
                        // Reprocess the same query in a separate cache namespace on device loss.
                        name = "cpu_fallback";
                        profile = Profile::default();
                        count = 0;
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if !control.live() {
                    break;
                }
                update(req, |cat| cat.finish_analysis(&task, frame.as_ref()))?;
            }
            count += 1;
            if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(120)) {
                emit(count as u64);
                last = Some(Instant::now());
            }
        }
        if !control.live() {
            update(req, |cat| {
                cat.review_analysis(
                    &id(),
                    &AnalysisEdit {
                        action: "pause".into(),
                        seq: cat.change_seq()?,
                        revisions: vec![],
                        choice: None,
                        elapsed_ms: None,
                    },
                )
            })?;
        }
    } else {
        ensure!(action == "suggestions", "未知分析命令")
    }
    let mut data = update(req, |cat| Ok(to_value(cat.suggestions(&query, &profile)?)?))?;
    data["backend"] = json!(name);
    data["model_id"] = json!(profile.model_id);
    Ok(data)
}

#[test]
fn real_pixels_without_placeholders() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("fixture.jpg");
    std::fs::write(&file, b"invalid jpeg")?;
    assert!(read_frame(&file, false)?.is_none());
    image::RgbImage::from_pixel(1536, 768, image::Rgb([90, 120, 90])).save(&file)?;
    let f = read_frame(&file, false)?.context("decode")?;
    assert_eq!((f.width, f.height), (512, 256));
    assert!(f.embedding.is_empty());
    let video = temp.path().join("fixture.mp4");
    std::fs::copy(&file, &video)?;
    assert!(read_frame(&video, false)?.is_none());
    assert!(backend(&json!({"profile":"unknown"})).is_err());
    assert!(crop(&json!({"zoom":32,"x":0.5,"y":0.5})).is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "measures native uncached decoder latency on a D3D11 workstation"]
fn compare_interactive_latency() -> Result<()> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("generated.jpg");
    image::RgbImage::from_fn(1280, 800, |x, y| {
        image::Rgb([(x / 5) as u8, (y / 3) as u8, ((x + y) / 8) as u8])
    })
    .save(&path)?;
    let sample = || -> Result<()> {
        let _p = ImagePermit::acquire();
        let image = thumb::decode_original(&path, 800)?;
        let bytes = thumb::encode_resized(image, 800)?;
        ensure!(bytes.len() > 1024, "empty output");
        Ok(())
    };
    sample()?;
    ensure!(
        read_frame(&path, true)?.is_some_and(|f| f.embedding.len() == 192),
        "D3D11 required"
    );
    for (mode, hardware) in [("idle", None), ("cpu", Some(false)), ("gpu", Some(true))] {
        let mut times = Vec::new();
        let finished = AtomicBool::new(false);
        let count = AtomicUsize::new(0);
        let start = Instant::now();
        std::thread::scope(|scope| -> Result<()> {
            let worker = scope.spawn(|| -> Result<()> {
                if let Some(hardware) = hardware {
                    while !finished.load(Ordering::Acquire) {
                        ensure!(read_frame(&path, hardware)?.is_some(), "decode failure");
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Ok(())
            });
            let run = (|| -> Result<()> {
                for _ in 0..24 {
                    let t = Instant::now();
                    sample()?;
                    times.push(t.elapsed().as_millis());
                }
                Ok(())
            })();
            finished.store(true, Ordering::Release);
            worker.join().expect("background worker")?;
            run
        })?;
        times.sort_unstable();
        eprintln!(
            "latency {mode} n=24 p50={}ms p95={}ms analyzed={} elapsed={}ms",
            times[11],
            times[22],
            count.load(Ordering::Relaxed),
            start.elapsed().as_millis()
        );
    }
    Ok(())
}
