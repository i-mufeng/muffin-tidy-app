//! The worker only sees bounded little-endian NCHW and CLS frames.
use super::{pixels::FLOATS, verified};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};
use tidy_catalog::analysis::semantic::Embedding;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    protocol: u32,
    model: String,
    preprocess: String,
    precision: String,
    ort: String,
    backend: String,
    files: BTreeMap<String, String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Cpu,
    Cuda,
}
impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Cuda => "cuda",
        }
    }
}

pub struct Pack {
    root: PathBuf,
    identity: String,
    names: std::collections::BTreeSet<String>,
    pub digest: String,
    pub model: String,
    pub cuda: bool,
    pub ort: String,
    reference: Vec<f32>,
    expected: Vec<f32>,
    // On Windows, pin all approved file handles without write/delete sharing.
    _leases: Vec<File>,
}
const PINS: &str = include_str!("approved.txt");
const MAX_MANIFEST: u64 = 64 * 1024;

fn manifest_bytes(path: &Path) -> Result<Vec<u8>> {
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_file() && info.len() <= MAX_MANIFEST,
        "清单无效或过大"
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_MANIFEST, "清单过大");
    Ok(bytes)
}

impl Pack {
    pub fn open(root: &Path) -> Result<Self> {
        let (_, identity) = tidy_catalog::directory_identity(root)?;
        let path = root.join("manifest.json");
        let bytes = manifest_bytes(&path)?;
        let digest = hex::encode(Sha256::digest(&bytes));
        ensure!(
            PINS.lines().any(|l| l.trim() == digest),
            "此离线包未经本版核准"
        );
        let mut leases = vec![verified(&path, &digest, MAX_MANIFEST)?];
        let m: Manifest = serde_json::from_slice(&bytes)?;
        ensure!(
            m.protocol == 1
                && m.model == "dinov2-small"
                && m.precision == "fp32"
                && m.preprocess == "dinov2-rgb224-v1"
                && matches!(m.backend.as_str(), "cpu" | "cuda"),
            "模型协议不匹配"
        );
        for name in [
            "muffin-vision.exe",
            "model.onnx",
            "reference.bin",
            "onnxruntime.dll",
        ] {
            ensure!(m.files.contains_key(name), "模型包不完整");
        }
        // Bound enumeration even when a user points at a huge directory.
        let mut count = 0;
        for item in std::fs::read_dir(root)? {
            item?;
            count += 1;
            ensure!(count <= m.files.len() + 1, "模型包目录存在未核验文件");
        }
        ensure!(count == m.files.len() + 1, "模型包缺少文件");
        let mut fixture = Vec::new();
        for (name, sha) in &m.files {
            ensure!(
                !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != "..",
                "清单文件名无效"
            );
            let mut file = verified(&root.join(name), sha, 2 * 1024 * 1024 * 1024)?;
            if name == "reference.bin" {
                ensure!(
                    file.metadata()?.len() == ((FLOATS + 384) * 4) as u64,
                    "参考张量长度无效"
                );
                file.rewind()?;
                fixture = read_floats(&mut file, FLOATS + 384)?;
            }
            leases.push(file);
        }
        let expected = fixture.split_off(FLOATS);
        Embedding::new(&digest, &expected)?;
        let names = m
            .files
            .keys()
            .cloned()
            .chain(std::iter::once("manifest.json".into()))
            .collect();
        let pack = Self {
            root: root.into(),
            identity,
            names,
            digest,
            model: m.files["model.onnx"].clone(),
            cuda: m.backend == "cuda",
            ort: m.ort,
            reference: fixture,
            expected,
            _leases: leases,
        };
        pack.recheck()?;
        Ok(pack)
    }

    pub fn recheck(&self) -> Result<()> {
        let (_, identity) = tidy_catalog::directory_identity(&self.root)?;
        ensure!(identity == self.identity, "模型包目录已替换");
        let mut pending = self.names.clone();
        for item in std::fs::read_dir(&self.root)? {
            let entry = item?;
            ensure!(
                entry.file_type()?.is_file()
                    && pending.remove(entry.file_name().to_str().context("未核验的模型目录项")?),
                "模型包内容已变化"
            );
        }
        ensure!(pending.is_empty(), "模型包缺少文件");
        Ok(())
    }
    pub fn contract(&self, backend: Backend) -> String {
        hex::encode(Sha256::digest(format!(
            "mtv1|{}|{}|{}",
            self.digest,
            backend.name(),
            super::pixels::POLICY
        )))
    }
}

struct Batch {
    id: u64,
    inputs: Vec<Vec<f32>>,
}
struct Answer {
    vectors: Vec<Vec<f32>>,
    micros: u64,
}
fn read_floats(reader: &mut impl Read, count: usize) -> Result<Vec<f32>> {
    let mut bytes = vec![0; count * 4];
    reader.read_exact(&mut bytes)?;
    let values = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect::<Vec<_>>();
    ensure!(values.iter().all(|v| v.is_finite()), "推理结果含非有限数");
    Ok(values)
}
fn exchange(out: &mut impl Write, input: &mut impl Read, b: &Batch) -> Result<Answer> {
    ensure!((1..=4).contains(&b.inputs.len()), "批次大小不符");
    let mut request = Vec::with_capacity(16 + b.inputs.len() * (FLOATS * 4 + 4));
    request.extend_from_slice(b"MTV1");
    request.extend_from_slice(&b.id.to_le_bytes());
    request.extend_from_slice(&(b.inputs.len() as u32).to_le_bytes());
    for (index, v) in b.inputs.iter().enumerate() {
        ensure!(
            v.len() == FLOATS && v.iter().all(|x| x.is_finite()),
            "输入张量不合格"
        );
        request.extend_from_slice(&(index as u32).to_le_bytes());
        for n in v {
            request.extend_from_slice(&n.to_le_bytes());
        }
    }
    out.write_all(&request)?;
    out.flush()?;
    let mut head = [0; 24];
    input.read_exact(&mut head)?;
    ensure!(head[..16] == request[..16], "推理批次不匹配");
    let mut vectors = Vec::new();
    for i in 0..b.inputs.len() {
        let mut index = [0; 4];
        input.read_exact(&mut index)?;
        ensure!(u32::from_le_bytes(index) == i as u32, "推理索引不匹配");
        vectors.push(read_floats(input, 384)?);
    }
    Ok(Answer {
        vectors,
        micros: u64::from_le_bytes(head[16..].try_into().unwrap()),
    })
}

fn receive<T>(channel: &Receiver<T>, timeout: Duration, live: &impl Fn() -> bool) -> Result<T> {
    let started = Instant::now();
    loop {
        ensure!(live(), "已停止推理");
        let remaining = timeout.saturating_sub(started.elapsed());
        ensure!(!remaining.is_zero(), "本地推理超时");
        match channel.recv_timeout(remaining.min(Duration::from_millis(40))) {
            Ok(v) => return Ok(v),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => bail!("本地推理进程已中断"),
        }
    }
}

pub struct Worker {
    child: Child,
    send: Sender<Batch>,
    answers: Receiver<Answer>,
    seq: u64,
    pub backend: Backend,
    contract: String,
    pub micros: u64,
    pub cosine: f64,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    pub fn launch(pack: &Pack, backend: Backend, live: &impl Fn() -> bool) -> Result<Self> {
        ensure!(
            live() && (backend == Backend::Cpu || pack.cuda),
            "推理后端不可用"
        );
        pack.recheck()?;
        let mut cmd = Command::new(pack.root.join("muffin-vision.exe"));
        cmd.arg(backend.name()).current_dir(&pack.root).env_clear();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let system = std::env::var_os("SystemRoot").context("缺少系统目录")?;
            let sys = Path::new(&system).join("System32");
            // Pace work before dispatch. A below-normal process can starve on
            // a busy host even after dispatch, including its pipe and startup
            // handshake. ORT is bounded to two threads with spinning off.
            use windows::Win32::System::Threading::{CREATE_NO_WINDOW, NORMAL_PRIORITY_CLASS};
            cmd.creation_flags((CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS).0)
                .env("SystemRoot", &system)
                .env("WINDIR", &system)
                .env("PATH", std::env::join_paths([&pack.root, &sys])?);
        }
        if backend == Backend::Cuda {
            // Permit the NVIDIA driver to reuse compiled kernels across jobs.
            let root = std::env::var_os("LOCALAPPDATA").context("缺少本机缓存目录")?;
            let cache = Path::new(&root)
                .join("MuffinTidy")
                .join("vision-kernels-v1");
            std::fs::create_dir_all(&cache)?;
            cmd.env("CUDA_CACHE_PATH", cache);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut writer = child.stdin.take().context("管道不可用")?;
        let mut reader = child.stdout.take().context("管道不可用")?;
        let (send, requests) = mpsc::channel::<Batch>();
        let (reply, answers) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let mut worker = Self {
            child,
            send,
            answers,
            seq: 0,
            backend,
            contract: pack.contract(backend),
            micros: 0,
            cosine: 0.0,
        };
        std::thread::Builder::new()
            .name("local-encoder-io".into())
            .spawn(move || {
                let mut hello = [0; 8];
                if reader.read_exact(&mut hello).is_err() || ready.send(hello).is_err() {
                    return;
                }
                for b in requests {
                    let Ok(v) = exchange(&mut writer, &mut reader, &b) else {
                        break;
                    };
                    if reply.send(v).is_err() {
                        break;
                    }
                }
            })?;
        let hello = receive(&started, Duration::from_secs(35), live)?;
        let expected = if backend == Backend::Cpu {
            *b"MTV1CPU\0"
        } else {
            *b"MTV1GPU\0"
        };
        ensure!(hello == expected, "执行后端握手不符");
        let result = worker.infer(vec![pack.reference.clone()], live)?;
        let norm = |v: &[f32]| v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
        worker.cosine = result[0]
            .iter()
            .zip(&pack.expected)
            .map(|(&a, &b)| f64::from(a) * f64::from(b))
            .sum::<f64>()
            / (norm(&result[0]) * norm(&pack.expected));
        ensure!(
            worker.cosine
                >= if backend == Backend::Cpu {
                    0.999
                } else {
                    0.995
                },
            "推理参考向量校验失败"
        );
        worker.micros = 0;
        Ok(worker)
    }

    pub fn infer(
        &mut self,
        inputs: Vec<Vec<f32>>,
        live: &impl Fn() -> bool,
    ) -> Result<Vec<Vec<f32>>> {
        self.seq += 1;
        ensure!(live(), "已取消");
        self.send
            .send(Batch {
                id: self.seq,
                inputs,
            })
            .map_err(|_| anyhow::anyhow!("推理管道已关闭"))?;
        // The driver's first kernel compilation can take over 90 seconds.
        let timeout = if self.seq == 1 && self.backend == Backend::Cuda {
            210
        } else {
            25
        };
        let response = receive(&self.answers, Duration::from_secs(timeout), live)?;
        ensure!(live(), "已取消");
        for v in &response.vectors {
            Embedding::new(&self.contract, v)?;
        }
        self.micros = self.micros.saturating_add(response.micros);
        Ok(response.vectors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_or_stale_frames_do_not_enter_the_cache() {
        let mut reply = Vec::<u8>::new();
        reply.extend_from_slice(b"MTV1");
        reply.extend_from_slice(&12u64.to_le_bytes());
        reply.extend_from_slice(&1u32.to_le_bytes());
        reply.extend_from_slice(&0u64.to_le_bytes());
        reply.extend_from_slice(&0u32.to_le_bytes());
        reply.extend_from_slice(&1f32.to_le_bytes());
        reply.resize(28 + 4 * 384, 0);
        let batch = Batch {
            id: 12,
            inputs: vec![vec![0.; FLOATS]],
        };
        let run = |mut v: &[u8]| exchange(&mut std::io::sink(), &mut v, &batch);
        assert_eq!(run(&reply).unwrap().vectors[0][0], 1.);
        for idx in [0, 4, 12, 24] {
            let mut bad = reply.clone();
            bad[idx] ^= 1;
            assert!(run(&bad).is_err());
        }
        assert!(run(&reply[..reply.len() - 1]).is_err());
        reply[28..32].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(run(&reply).is_err());
        assert!(exchange(
            &mut Vec::new(),
            &mut &[][..],
            &Batch {
                id: 0,
                inputs: vec![vec![]]
            }
        )
        .is_err());
    }

    #[test]
    fn stopped_crashed_or_hung_worker_is_bounded() {
        let (tx, rx) = mpsc::channel::<()>();
        assert!(receive(&rx, Duration::from_secs(2), &|| false).is_err());
        assert!(receive(&rx, Duration::from_millis(1), &|| true).is_err());
        drop(tx);
        assert!(receive(&rx, Duration::from_secs(2), &|| true).is_err());
    }
    #[test]
    #[ignore = "requires the approved CUDA pack and a GPU"]
    fn device_loss_and_wrong_reference() -> Result<()> {
        use crate::vision::{DeviceFailure, Runner};
        let mut pack = Pack::open(&dunce::canonicalize(
            std::env::var_os("P9_PACK").context("P9_PACK")?,
        )?)?;
        ensure!(pack.cuda, "requires CUDA");
        let live = || true;
        let mut runner = Runner::new(&pack, true);
        let mut lost = Vec::new();
        for (backend, batch) in [(Backend::Cuda, 4), (Backend::Cuda, 1), (Backend::Cpu, 1)] {
            assert_eq!(runner.lane.unwrap().backend, backend);
            assert_eq!(runner.lane.unwrap().batch, batch);
            assert_eq!(
                runner
                    .predict(vec![pack.reference.clone(); batch], &live)?
                    .len(),
                batch
            );
            let t = Instant::now();
            let child = &mut runner.worker.as_mut().unwrap().child;
            child.kill()?;
            child.wait()?;
            assert!(runner
                .predict(vec![pack.reference.clone()], &live)
                .unwrap_err()
                .is::<DeviceFailure>());
            lost.push(t.elapsed().as_millis());
            runner.retry();
        }
        assert!(runner.lane.is_none());
        assert_eq!(runner.retries, 3);
        println!("P9_LOST_MS {lost:?}");
        drop(runner);
        pack.expected.iter_mut().for_each(|x| *x = -*x);
        assert!(Worker::launch(&pack, Backend::Cpu, &live)
            .err()
            .unwrap()
            .to_string()
            .contains("参考"));
        Ok(())
    }
    #[test]
    fn manifest_reader_rejects_non_files_and_oversize_inputs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(manifest_bytes(dir.path()).is_err());
        let path = dir.path().join("manifest.json");
        File::create(&path)?.set_len(MAX_MANIFEST)?;
        assert_eq!(manifest_bytes(&path)?.len() as u64, MAX_MANIFEST);
        File::create(&path)?.set_len(MAX_MANIFEST + 1)?;
        assert!(manifest_bytes(&path).is_err());
        Ok(())
    }
    #[test]
    fn no_arbitrary_executable() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Pack::open(dir.path()).is_err());
        std::fs::write(dir.path().join("manifest.json"), b"{}").unwrap();
        assert!(Pack::open(dir.path()).is_err());
    }
}
