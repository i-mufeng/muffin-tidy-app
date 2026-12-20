//! Disposable decoder. The parent supplies no filenames and closes stdin
//! after the exact verified segment. Only two raw RGB planes can return.
use super::*;
use anyhow::{bail, Context};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const SWITCH: &str = "--mtidy-frames-v1";
const MAGIC: &[u8] = b"MTFR01";
const WINDOW: Duration = Duration::from_secs(8);
const ERRORS: [&str; 4] = [
    "无法解码视频帧",
    media::CODEC,
    media::METADATA,
    media::TIMING,
];

fn run() -> Result<()> {
    let mut data = vec![];
    std::io::stdin()
        .lock()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)?;
    ensure!((8..=MAX_BYTES).contains(&data.len()), "视频段不完整");
    let track = track::parse(&data)?;
    let result = media::decode(&data, &track);
    let mut output = std::io::stdout().lock();
    output.write_all(MAGIC)?;
    match result {
        Ok(pair) => {
            output.write_all(&[0])?;
            for f in pair {
                output.write_all(&f.pts_100ns.to_le_bytes())?;
                output.write_all(f.pixels.as_raw())?;
            }
        }
        Err(err) => {
            let id = ERRORS
                .iter()
                .position(|s| *s == err.to_string())
                .unwrap_or(0);
            output.write_all(&[1 + id as u8])?;
        }
    }
    output.flush()?;
    Ok(())
}

pub(crate) fn run_worker_if_requested() -> bool {
    if std::env::args_os().nth(1).is_some_and(|s| s == SWITCH) {
        let _ = run();
        return true;
    }
    false
}

fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut buf = [0; N];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

fn receive(mut input: impl Read, track: &track::Track) -> Result<[Frame; 2]> {
    let tag = read::<6>(&mut input)?;
    // The test executable writes a harness banner before our entry point.
    #[cfg(test)]
    let mut tag = tag;
    #[cfg(test)]
    for _ in 0..512 {
        if tag == MAGIC {
            break;
        }
        tag.rotate_left(1);
        tag[5] = read::<1>(&mut input)?[0];
    }
    ensure!(tag == MAGIC, FrameError("无法识别取帧结果"));
    let status = read::<1>(&mut input)?[0];
    if status != 0 {
        bail!(FrameError(
            ERRORS.get(status as usize - 1).unwrap_or(&ERRORS[0])
        ));
    }
    let rotation = track.rotation;
    let (width, height) = if rotation.is_multiple_of(180) {
        (track.width, track.height)
    } else {
        (track.height, track.width)
    };
    let mut one = || -> Result<Frame> {
        let pts_100ns = i64::from_le_bytes(read(&mut input)?);
        let mut pixels = RgbImage::new(width, height);
        input.read_exact(pixels.as_mut())?;
        Ok(Frame {
            pixels,
            pts_100ns,
            rotation,
        })
    };
    let pair = [one()?, one()?];
    ensure!(input.read(&mut [0])? == 0, "取帧结果过长");
    Ok(pair)
}

fn invoke() -> Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.creation_flags(0x08000000) // CREATE_NO_WINDOW
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(not(test))]
    cmd.arg(SWITCH);
    #[cfg(test)]
    cmd.args([
        "--exact",
        "vision::frames::worker::decoder_entry",
        "--nocapture",
    ])
    .env("MTIDY_V13_TEST_CHILD", "1");
    Ok(cmd)
}

// libtest has its own main. Only the child spawned by invoke reads the pipe.
#[cfg(test)]
#[test]
fn decoder_entry() {
    if std::env::var_os("MTIDY_V13_TEST_CHILD").is_some() {
        std::process::exit(i32::from(run().is_err()));
    }
    // No bytes from a failed codec or truncated output can become pixels.
    let track = track::Track {
        width: 4,
        height: 2,
        rotation: 0,
        duration: SECOND,
        times: vec![0, SECOND / 2],
        offset: 0,
        hevc: true,
        full: false,
    };
    let mut data = MAGIC.to_vec();
    data.push(2);
    assert_eq!(
        receive(data.as_slice(), &track).err().unwrap().to_string(),
        media::CODEC
    );
    data[6] = 0;
    data.extend([0; 63]);
    assert!(receive(data.as_slice(), &track).is_err());
    data.extend([0; 2]);
    assert!(receive(data.as_slice(), &track).is_err());
}

pub(super) fn extract(data: &[u8], live: &impl Fn() -> bool) -> Result<[Frame; 2]> {
    let start = Instant::now();
    let track = track::parse(data)?;
    ensure!(live(), FrameError("取帧已停止"));
    let mut child = invoke()?.spawn()?;
    std::thread::scope(|scope| {
        let result = (|| {
            let mut writer = child.stdin.take().context(FrameError("取帧管道不可用"))?;
            let reader = child.stdout.take().context(FrameError("取帧管道不可用"))?;
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("motion-rgb".into())
                .spawn_scoped(scope, move || {
                    let response = writer
                        .write_all(data)
                        .map_err(anyhow::Error::from)
                        .and_then(|_| {
                            drop(writer);
                            receive(reader, &track)
                        });
                    let _ = tx.send(response);
                })?;
            loop {
                ensure!(live(), FrameError("取帧已停止"));
                let left = WINDOW
                    .checked_sub(start.elapsed())
                    .context(FrameError("取帧超过 8 秒"))?;
                match rx.recv_timeout(left.min(Duration::from_millis(25))) {
                    Ok(v) => {
                        ensure!(start.elapsed() < WINDOW, FrameError("取帧超过 8 秒"));
                        return v;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => bail!(FrameError("取帧进程异常终止")),
                }
            }
        })();
        // Closing both pipe peers unblocks even a writer stuck behind a
        // nonresponsive decoder. Never join that thread before terminating.
        let _ = child.kill();
        let _ = child.wait();
        result
    })
}
