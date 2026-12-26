//! Opt-in scale probe for the real v4 catalog, the descriptor store and JPEG preview.
//! Synthetic rows are private to a new tempdir. The vectors are deterministic stand-ins,
//! so none of these results are inference rates or a claim about GPU performance.
use super::cache::{Cache, Hit, Key};
use crate::{thumb, ImagePermit};
use anyhow::{ensure, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Barrier,
    },
    time::{Duration, Instant},
};
use tidy_catalog::{analysis::Profile, decisions::Query, Catalog};

fn seed(root: &Path, media: &Path, size: usize, shuffled: bool) -> Result<()> {
    let catalog = Catalog::create(root, media)?;
    let root_id = catalog.root_id().to_owned();
    drop(catalog);
    let mut db = Connection::open(root.join("catalog.sqlite"))?;
    let tx = db.transaction()?;
    let visual = json!({"device":null,"width":640,"height":400,"orientation":1,
        "difference":0,"average":0,"blocks":vec![100;72],"factors":[0.7,0.8,0.6],
        "reason":"synthetic","embedding":[]});
    // 8 members per burst. Keep the production schema, indexes, query,
    // exposure transaction and scoring path, avoiding 100k file copies.
    // The three multipliers are coprime with both supported sizes. The
    // default still gives exactly the original, sequential P9 fixture.
    let (asset, file, time) = if shuffled {
        (7457, 2027, 3463)
    } else {
        (1, 1, 1)
    };
    tx.execute(
        "CREATE TEMP TABLE samples AS
        WITH RECURSIVE seq(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM seq WHERE n+1<?1)
        SELECT printf('%032x',n*?2%?1) id,printf('%032x',n*?3%?1) file,printf('%064x',n) sha,
        datetime('2025-01-01','+'||((n*?4%?1/8)*20)||' seconds') taken FROM seq",
        params![size, asset, file, time],
    )?;
    tx.execute_batch("INSERT INTO files SELECT file,sha,1024 FROM samples;
        INSERT INTO imports(batch_id,source_ref,source_identity,source_verify,enumeration_state,state)
        VALUES('s','fixture','synthetic','verified','complete','complete');
        INSERT INTO import_items(item_id,batch_id,source_relpath,kind,bytes,source_verify,hidden,outcome,file_id)
        SELECT id,'s',id||'.jpg','photo',1024,'verified',0,'copied',file FROM samples;
        INSERT INTO assets SELECT id,1,'complete',taken,'synthetic',0 FROM samples;
        INSERT INTO asset_versions SELECT id,1,sha,json_array(json_object('file_id',file,
            'meta',json_object('capture_time',taken,'source','Original'))),'complete',0 FROM samples;
        INSERT INTO asset_members SELECT id,1,'photo',0,file,1,id||'.jpg','jpg','' FROM samples;
        INSERT INTO decisions(asset_id,asset_rev,change_seq) SELECT id,1,0 FROM samples;")?;
    tx.execute(
        "INSERT INTO locations SELECT file,?,id,id,'healthy','2025-01-01' FROM samples",
        [root_id],
    )?;
    let p = Profile::default();
    tx.execute(
        "INSERT INTO analysis_cache SELECT file,sha,?,?,?,NULL FROM samples",
        params![p.model_id, p.preprocessing_rev, visual.to_string()],
    )?;
    tx.commit()?;
    Ok(())
}

fn elapsed_ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
fn sample_key(n: usize) -> Result<Key> {
    Key::new(
        &format!("{n:064x}"),
        "still",
        None,
        "benchmark-v1",
        &"a".repeat(64),
        &"b".repeat(64),
        "cpu",
    )
}
fn exercise(cache: &mut Cache, n: usize, changed: bool) -> Result<Value> {
    let start = Instant::now();
    let mut misses = 0;
    for first in (0..n).step_by(4) {
        let keys = (first..first + 4)
            .map(|i| sample_key(if changed && i % 100 == 0 { n + i } else { i }))
            .collect::<Result<Vec<_>>>()?;
        let hits = cache.read(&keys, false)?;
        let mut rows = Vec::new();
        for (i, (k, hit)) in keys.into_iter().zip(hits).enumerate() {
            if !matches!(hit, Hit::Vector(_)) {
                let mut v = vec![0.0; 384];
                v[(first + i) % 384] = 1.0;
                rows.push((k, Some(v)));
            }
        }
        misses += rows.len();
        if !rows.is_empty() {
            cache.write(&rows, || true)?;
        }
    }
    let d = start.elapsed();
    Ok(json!({"misses":misses,"elapsed_ms":elapsed_ms(d),"records_s":n as f64/d.as_secs_f64()}))
}

#[cfg(windows)]
fn peak_rss() -> Option<usize> {
    use windows::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = std::mem::size_of_val(&counters) as u32;
    counters.cb = size;
    // SAFETY: counters is writable for exactly size bytes, the handle is a pseudo handle.
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size).ok()?;
    }
    Some(counters.PeakWorkingSetSize)
}

#[cfg(not(windows))]
fn peak_rss() -> Option<usize> {
    None
}

fn preview(path: &Path) -> Result<Duration> {
    let start = Instant::now();
    let _permit = ImagePermit::acquire();
    let image = thumb::decode_original(path, 800)?;
    let jpeg = thumb::encode_resized(image, 800)?;
    ensure!(jpeg.len() > 1024, "empty preview");
    Ok(start.elapsed())
}

fn round(path: &Path, cache: &mut Cache, n: usize, busy: bool) -> Result<(Vec<Duration>, usize)> {
    let stop = AtomicBool::new(false);
    let barrier = Barrier::new(2);
    let continuous = std::env::var("P9_CONTINUOUS").is_ok_and(|s| s == "1");
    std::thread::scope(|scope| -> Result<_> {
        let worker = scope.spawn(|| -> Result<usize> {
            barrier.wait();
            let mut count = 0;
            while busy && !stop.load(Ordering::Acquire) {
                if let Err(e) = super::yield_to_preview(&|| !stop.load(Ordering::Acquire)) {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    return Err(e);
                }
                let keys = (count..count + 4)
                    .map(|i| sample_key(i % n))
                    .collect::<Result<Vec<_>>>()?;
                let hits = cache.read(&keys, false)?;
                ensure!(
                    hits.iter().all(|h| matches!(h, Hit::Vector(_))),
                    "unexpected cache miss"
                );
                count += 4;
            }
            Ok(count)
        });
        barrier.wait();
        let result = (0..100)
            .map(|_| {
                if !continuous {
                    thread::sleep(Duration::from_millis(16));
                }
                preview(path)
            })
            .collect::<Result<Vec<_>>>();
        stop.store(true, Ordering::Release);
        let reads = worker.join().expect("benchmark worker")?;
        ensure!(
            !busy || continuous || reads > 0,
            "no background cache reads during preview"
        );
        Ok((result?, reads))
    })
}

fn preview_latency(path: &Path, cache: &mut Cache, n: usize) -> Result<Value> {
    image::RgbImage::from_fn(1600, 1000, |x, y| {
        image::Rgb([(x / 7) as u8, (y / 4) as u8, ((x + y) / 8) as u8])
    })
    .save(path)?;
    let first = preview(path)?;
    let mut idle = Vec::new();
    let mut busy = Vec::new();
    let mut rounds = vec![];
    for r in 0..3 {
        for loaded in [r % 2 == 0, r % 2 != 0] {
            let (mut samples, reads) = round(path, cache, n, loaded)?;
            samples.sort_unstable();
            rounds.push(json!({"round":r+1,"background":loaded,"n":samples.len(),
                "p95_ms":elapsed_ms(samples[94]),"cache_reads":reads}));
            if loaded {
                busy.extend(samples)
            } else {
                idle.extend(samples)
            }
        }
    }
    idle.sort_unstable();
    busy.sort_unstable();
    let i = elapsed_ms(idle[284]);
    let b = elapsed_ms(busy[284]);
    Ok(
        json!({"first_ms":elapsed_ms(first),"idle_p95_ms":i,"warm_cache_p95_ms":b,"ratio":b/i,"rounds":rounds,
            "preview_gap_ms":if std::env::var("P9_CONTINUOUS").is_ok_and(|s|s=="1"){0}else{16}}),
    )
}

#[test]
#[ignore = "scale probe, run with --release --ignored --exact and P9_ASSETS=10000 or 100000"]
fn catalog_and_cache_scale() -> Result<()> {
    let n = std::env::var("P9_ASSETS")
        .unwrap_or_else(|_| "10000".into())
        .parse::<usize>()?;
    ensure!(matches!(n, 10_000 | 100_000), "expected 10k or 100k assets");
    let temp = tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir())?)?;
    let index = temp.path().join("index");
    let media = temp.path().join("media");
    let store = temp.path().join("derived");
    fs::create_dir(&index)?;
    fs::create_dir(&media)?;
    let shuffled = std::env::var("P9_SHUFFLE").is_ok_and(|s| s == "1");
    seed(&index, &media, n, shuffled)?;
    let mut query = vec![];
    let mut passes = vec![];
    for pass in 0..3 {
        let start = Instant::now();
        let catalog = Catalog::open(&index, &media)?;
        let opened = start.elapsed();
        let first = Query {
            limit: 12,
            ..Default::default()
        };
        let start = Instant::now();
        let page = catalog.vision_candidates(&first, &Profile::default())?;
        let queried = start.elapsed();
        ensure!(
            page.total == n / 8 && page.analyzed == n,
            "unexpected grouping: {} groups, {} scored",
            page.total,
            page.analyzed
        );
        let start = Instant::now();
        let initial = catalog.stats()?;
        let stats_cold = start.elapsed();
        let start = Instant::now();
        let next = catalog.vision_candidates(
            &Query {
                offset: first.limit,
                seq: Some(page.seq),
                ..first.clone()
            },
            &Profile::default(),
        )?;
        let second = start.elapsed();
        let start = Instant::now();
        let refreshed = catalog.stats()?;
        let stats_refresh = start.elapsed();
        ensure!(
            initial.assets == n as u64
                && refreshed.assets == initial.assets
                && refreshed.exposure_seq >= initial.exposure_seq
                && refreshed.pending_changes,
            "stale catalog counts after changing page"
        );
        let start = Instant::now();
        let again = catalog.vision_candidates(&first, &Profile::default())?;
        let revisit = start.elapsed();
        ensure!(
            next.total == page.total
                && next.analyzed == n
                && next.groups.len() == first.limit
                && next
                    .groups
                    .iter()
                    .all(|g| page.groups.iter().all(|p| p.group_id != g.group_id))
                && serde_json::to_value(&again)? == serde_json::to_value(&page)?,
            "candidate pages overlap or differ after revisiting"
        );
        query.push(
            json!({"pass":pass,"open_ms":elapsed_ms(opened),"first_page_ms":elapsed_ms(queried),
            "second_page_ms":elapsed_ms(second),"revisit_ms":elapsed_ms(revisit),
            "initial_stats_ms":elapsed_ms(stats_cold),"refresh_stats_ms":elapsed_ms(stats_refresh),
            "groups":page.total,"assets":page.analyzed,"peak_rss_bytes":peak_rss()}),
        );
        let mut cache = Cache::open(&store, catalog.library_id(), catalog.epoch(), 0)?;
        let run = exercise(&mut cache, n, pass == 2)?;
        ensure!(run["misses"] == [n, 0, n / 100][pass], "unexpected misses");
        passes.push(run);
    }
    let cache_bytes =
        walkdir::WalkDir::new(&store)
            .into_iter()
            .try_fold(0u64, |size, e| -> Result<u64> {
                let e = e?;
                Ok(if e.file_type().is_file() {
                    size + e.metadata()?.len()
                } else {
                    size
                })
            })?;
    let catalog = Catalog::open(&index, &media)?;
    let mut cache = Cache::open(&store, catalog.library_id(), catalog.epoch(), 0)?;
    let previews = preview_latency(&temp.path().join("preview.jpg"), &mut cache, n)?;
    println!(
        "P9_SCALE {}",
        json!({"assets":n,"shuffled":shuffled,"query":query,"cache":passes,"preview":previews,
        "cache_bytes":cache_bytes,"peak_rss_bytes":peak_rss(),"peak_vram_bytes":null,
        "scope":"synthetic catalog, real queries and JPEG previews; generated vectors, no inference"})
    );
    Ok(())
}

// Windows test host only. The device sample is for the entire first adapter,
// not the allocation of any one process. Missing nvidia-smi is not zero VRAM.
use super::{
    encoder::{Backend, Pack, Worker},
    pixels::Original,
};
use anyhow::Context;
use sha2::{Digest, Sha256};
use std::{process::Command, sync::mpsc, thread};

#[derive(serde::Serialize)]
struct Sample {
    used_mib: f64,
    total_mib: f64,
    utilization_pct: f64,
    celsius: f64,
}
fn device_sample() -> Option<Sample> {
    let path = std::path::PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32")
        .join("nvidia-smi.exe");
    let output = Command::new(path)
        .args([
            "--query-gpu=memory.used,memory.total,utilization.gpu,temperature.gpu",
            "--format=csv,noheader,nounits",
            "-i",
            "0",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let line = std::str::from_utf8(&output.stdout).ok()?.lines().next()?;
    let mut fields = line.split(',').map(|v| v.trim().parse().ok());
    Some(Sample {
        used_mib: fields.next()??,
        total_mib: fields.next()??,
        utilization_pct: fields.next()??,
        celsius: fields.next()??,
    })
}
fn measured_gpu(f: impl FnOnce() -> Result<Value>) -> Result<Value> {
    let start = device_sample();
    let (tx, rx) = mpsc::channel();
    let sampling = thread::spawn(move || {
        let mut samples = vec![];
        while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(500))
        {
            if let Some(sample) = device_sample() {
                samples.push(sample);
            }
        }
        samples
    });
    let result = f();
    let _ = tx.send(());
    let samples = sampling.join().expect("sample device");
    let mut output = result?;
    let end = device_sample();
    let observed = || start.iter().chain(&samples).chain(&end);
    let peak = observed().map(|s| s.used_mib).reduce(f64::max);
    let hottest = observed().map(|s| s.celsius).reduce(f64::max);
    output["gpu0"] = json!({"start":start,"end":end,"peak_used_mib":peak,"peak_celsius":hottest,"interval_samples":samples.len()});
    Ok(output)
}

fn tensor(path: &Path, sha: &str) -> Result<Vec<f32>> {
    let _permit = ImagePermit::background();
    Original::open(path, sha)?.tensor()
}

// Only one producer holds an image permit, and at most one prepared batch can
// wait for inference. Cancellation releases the blocked sender by dropping rx.
fn stream(
    worker: &mut Worker,
    path: &Path,
    sha: &str,
    batch: usize,
    stop: &AtomicBool,
) -> Result<Value> {
    let start = Instant::now();
    let initial_us = worker.micros;
    let mut processed = 0;
    let mut completed_in_window = 0;
    let live = || !stop.load(Ordering::Acquire);
    thread::scope(|scope| -> Result<()> {
        let (tx, rx) = mpsc::sync_channel(1);
        let producer = scope.spawn(move || -> Result<()> {
            while live() {
                let mut input = Vec::new();
                for _ in 0..batch {
                    if let Err(e) = super::throttle_model(&live) {
                        if !live() {
                            return Ok(());
                        }
                        return Err(e);
                    }
                    input.push(tensor(path, sha)?);
                }
                if tx.send(input).is_err() {
                    break;
                }
            }
            Ok(())
        });
        let run = (|| -> Result<()> {
            while live() {
                let Ok(input) = rx.recv() else { break };
                if let Err(e) = super::throttle_model(&live) {
                    if !live() {
                        break;
                    }
                    return Err(e);
                }
                // Drain a batch already dispatched to keep the same worker for the next round.
                processed += worker.infer(input, &|| true)?.len();
                if live() {
                    completed_in_window = processed;
                }
            }
            Ok(())
        })();
        drop(rx);
        producer.join().expect("tensor producer")?;
        run
    })?;
    let elapsed = start.elapsed();
    Ok(
        json!({"images":processed,"images_before_stop":completed_in_window,"wall_ms":elapsed_ms(elapsed),
        "images_s":processed as f64/elapsed.as_secs_f64(),"inference_us":worker.micros-initial_us}),
    )
}

fn warm_idle(
    worker: &mut Worker,
    path: &Path,
    sha: &str,
    batch: usize,
    seconds: u64,
) -> Result<Value> {
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_secs(seconds));
            stop.store(true, Ordering::Release);
        });
        stream(worker, path, sha, batch, &stop)
    })
}

fn compare(worker: &mut Worker, path: &Path, sha: &str, batch: usize) -> Result<Value> {
    let mut idle = Vec::new();
    let mut concurrent = Vec::new();
    let mut rounds = Vec::new();
    for i in 0..3 {
        for busy in [i % 2 == 1, i % 2 == 0] {
            let stop = AtomicBool::new(false);
            let (mut samples, load, drain) = thread::scope(|scope| -> Result<_> {
                let task = busy.then(|| scope.spawn(|| stream(worker, path, sha, batch, &stop)));
                let samples = (0..100)
                    .map(|_| {
                        // Allow the background pipeline to progress between user actions.
                        thread::sleep(Duration::from_millis(16));
                        preview(path)
                    })
                    .collect::<Result<Vec<_>>>();
                let drain = Instant::now();
                stop.store(true, Ordering::Release);
                let load = task
                    .map(|t| t.join().expect("preview worker"))
                    .transpose()?;
                if let Some(report) = &load {
                    ensure!(
                        report["images_before_stop"].as_u64().unwrap_or(0) >= batch as u64,
                        "background pipeline did not complete one batch in preview round {}",
                        i + 1
                    );
                }
                Ok((samples?, load, elapsed_ms(drain.elapsed())))
            })?;
            samples.sort_unstable();
            rounds.push(
                json!({"round":i+1,"loaded":busy,"p95_ms":elapsed_ms(samples[94]),
                "batch_drain_ms":drain,"samples":samples.len(),"pipeline":load}),
            );
            if busy {
                concurrent.extend(samples)
            } else {
                idle.extend(samples)
            }
        }
    }
    idle.sort_unstable();
    concurrent.sort_unstable();
    let baseline = elapsed_ms(idle[284]);
    let active = elapsed_ms(concurrent[284]);
    Ok(
        json!({"idle_p95_ms":baseline,"concurrent_p95_ms":active,"ratio":active/baseline,"rounds":rounds}),
    )
}

#[test]
#[ignore = "sustained real model and preview probe, requires P9_PACK and P9_BACKEND"]
fn model_preview_load() -> Result<()> {
    let pack_path = std::env::var_os("P9_PACK").context("P9_PACK required")?;
    let backend = match std::env::var("P9_BACKEND").as_deref() {
        Ok("cpu") => Backend::Cpu,
        Ok("cuda") => Backend::Cuda,
        _ => anyhow::bail!("P9_BACKEND must be cpu or cuda"),
    };
    let batch = if backend == Backend::Cuda { 4 } else { 1 };
    let proxy = std::env::var("P9_PROXY").is_ok_and(|s| s == "1");
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("synthetic.jpg");
    image::RgbImage::from_fn(1600, 1000, |x, y| {
        image::Rgb([(x / 7) as u8, (y / 4) as u8, ((x + y) / 8) as u8])
    })
    .save(&path)?;
    let sha = hex::encode(Sha256::digest(fs::read(&path)?));
    let before = device_sample();
    let start = Instant::now();
    let pack = Pack::open(Path::new(&pack_path))?;
    let verify_ms = elapsed_ms(start.elapsed());
    let start = Instant::now();
    let mut worker = Worker::launch(&pack, backend, &|| true)?;
    let launch = elapsed_ms(start.elapsed());
    let start = Instant::now();
    let tensor = tensor(&path, &sha)?;
    let decode = elapsed_ms(start.elapsed());
    let first = worker.infer(vec![tensor.clone()], &|| true)?;
    ensure!(first.len() == 1, "missing first output");
    let first_elapsed = elapsed_ms(start.elapsed());
    let first_preview = elapsed_ms(preview(&path)?);
    let warmup = measured_gpu(|| warm_idle(&mut worker, &path, &sha, batch, 5))?;
    let sustained = measured_gpu(|| warm_idle(&mut worker, &path, &sha, batch, 10))?;
    let previews = measured_gpu(|| compare(&mut worker, &path, &sha, batch))?;
    let mut controlled_load = None;
    if proxy {
        let mut second = Worker::launch(&pack, backend, &|| true)?;
        let stop = AtomicBool::new(false);
        let result = thread::scope(|scope| -> Result<Value> {
            let other = scope.spawn(|| -> Result<usize> {
                let mut count = 0;
                while !stop.load(Ordering::Acquire) {
                    count += second.infer(vec![tensor.clone(); batch], &|| true)?.len();
                }
                Ok(count)
            });
            let observed = measured_gpu(|| compare(&mut worker, &path, &sha, batch));
            stop.store(true, Ordering::Release);
            let count = other.join().expect("independent proxy worker")?;
            ensure!(
                count > 0,
                "independent worker did not complete any inference"
            );
            Ok(json!({"secondary_inferred":count,"preview":observed?}))
        })?;
        controlled_load = Some(result);
    }
    println!(
        "P9_DEVICE {}",
        json!({"backend":backend.name(),"batch":batch,
        "pack":pack.digest,"model":pack.model,"ort":pack.ort,"protocol":"p9-preview-v1",
        "scope":"synthetic JPEG, verified decode, one producer, ORT, JPEG previews. Proxy is a second local encoder, not Immich.",
        "reference_cosine":worker.cosine,"pack_verify_ms":verify_ms,"worker_start_and_reference_ms":launch,
        "first_decode_ms":decode,"first_processed_ms":first_elapsed,"first_preview_ms":first_preview,
        "gpu0_before":before,"warmup":warmup,"sustained":sustained,"preview":previews,"proxy":controlled_load,
        "host_peak_rss_bytes":peak_rss()})
    );
    Ok(())
}
