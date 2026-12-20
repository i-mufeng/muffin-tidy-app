use super::*;
#[cfg(windows)]
use std::{os::windows::process::CommandExt, process::Command};

#[cfg(windows)]
#[test]
fn reject_ambiguous_pts_and_dimensions() {
    assert_eq!(media::pts(Some(3), Some(4), 5).unwrap(), 4);
    for value in [None, Some(-1), Some(2), Some(3), Some(5)] {
        assert!(media::pts(Some(3), value, 5).is_err());
    }
    assert!(dimensions(2160, 3840));
    for dims in [(0, 32), (3, 16), (65536, 65536), (4096, 4096)] {
        assert!(!dimensions(dims.0, dims.1));
    }
}

#[test]
fn rejects_empty_segments_and_cancellation() {
    let msg = extract(&[], &|| true).err().unwrap().context("outer error");
    assert_eq!(reason(&msg), Some("视频段为空或超过 128 MiB"));
    assert_eq!(reason(&anyhow::anyhow!("private path")), None);
    assert!(extract(&[0; 16], &|| false).is_err());
}

#[cfg(windows)]
pub(crate) fn fixture(output: &std::path::Path, filter: &str) -> Result<Vec<u8>> {
    fixture_color(output, filter, "bt709")
}

#[cfg(windows)]
fn fixture_color(output: &std::path::Path, filter: &str, matrix: &str) -> Result<Vec<u8>> {
    let filters = format!(
        "{filter},setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace={matrix}"
    );
    let mut cmd = Command::new("ffmpeg");
    cmd.creation_flags(0x08000000).args([
        "-nostdin",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x180:rate=8:duration=2",
    ]);
    // The longer AAC track in the MOV must not move either target.
    // Also test ordinary H.264 B-frames with a positive edit offset.
    if output.extension().is_some_and(|ext| ext == "mov") {
        cmd.args([
            "-f",
            "lavfi",
            "-i",
            "sine=f=659:duration=2.2",
            "-c:a",
            "aac",
        ]);
    } else {
        cmd.args(["-an", "-bf", "0"]);
    }
    let status = cmd
        .args([
            "-vf",
            &filters,
            "-fps_mode",
            "vfr",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-pix_fmt",
            "yuv420p",
        ])
        .args([
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            matrix,
            "-color_range",
            "tv",
            "-movflags",
            "+faststart+write_colr",
        ])
        .arg(output)
        .status()?;
    ensure!(status.success(), "ffmpeg failed");
    Ok(std::fs::read(output)?)
}

#[cfg(windows)]
#[test]
#[ignore = "requires ffmpeg and Windows Media Foundation"]
fn real_samples() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for name in ["video.mp4", "video.mov"] {
        let b = fixture(&dir.path().join(name), "null")?;
        assert!(extract(&b[..b.len() - 8], &|| true).is_err());
        let t = track::parse(&b)?;
        let decoded = media::decode(&b, &t)?;
        let other = extract(&b, &|| true)?;
        for (i, f) in decoded.iter().enumerate() {
            assert_eq!(f.pts_100ns, [5_000_000, 15_000_000][i]);
            assert_eq!(f.pixels, other[i].pixels);
            assert_eq!(f.pixels.dimensions(), (320, 180));
        }
    }
    // Portrait macroblock padding is on the right. It must not appear
    // in the frame or move the start of the UV plane.
    let portrait = fixture(&dir.path().join("portrait.mp4"), "scale=1080:1920,setsar=1")?;
    let [first, last] = extract(&portrait, &|| true)?;
    assert_eq!(first.pixels.dimensions(), (1080, 1920));
    assert_eq!((first.pts_100ns, last.pts_100ns), (5_000_000, 15_000_000));
    let original = dir.path().join("video.mp4");
    let mut ed = std::fs::read(&original)?;
    let base = extract(&ed, &|| true)?;
    // A positive edit on this stream would trim the first samples.
    let edit = ed.windows(4).position(|w| w == b"elst").unwrap();
    ed[edit + 16..edit + 20].copy_from_slice(&20000u32.to_be_bytes());
    assert!(extract(&ed, &|| true).is_err());
    // Contradict the signal in the SPS with an apparently safe container.
    let mut conflict = fixture_color(&dir.path().join("wrong.mp4"), "null", "bt2020nc")?;
    let color = conflict.windows(4).position(|w| w == b"nclx").unwrap();
    conflict[color + 8..color + 10].copy_from_slice(&1u16.to_be_bytes());
    let mismatch = extract(&conflict, &|| true).err().unwrap();
    assert_eq!(reason(&mismatch), Some(media::METADATA));
    for angle in [90, 180, 270] {
        let rotated = dir.path().join(format!("rotated-{angle}.mp4"));
        let status = Command::new("ffmpeg")
            .creation_flags(0x08000000)
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-display_rotation",
                &angle.to_string(),
                "-i",
            ])
            .arg(&original)
            .args(["-c", "copy"])
            .arg(&rotated)
            .status()?;
        ensure!(status.success(), "ffmpeg failed");
        let pair = extract(&std::fs::read(rotated)?, &|| true)?;
        assert_eq!(pair[0].rotation, angle);
        let turn = match angle {
            90 => image::imageops::rotate270,
            180 => image::imageops::rotate180,
            _ => image::imageops::rotate90,
        };
        assert_eq!(pair[0].pixels, turn(&base[0].pixels));
    }
    let b = fixture(
        &dir.path().join("variable.mp4"),
        "select='not(eq(n,4)+eq(n,5)+eq(n,12))'",
    )?;
    // No samples at 4, 5, 12. The 75% target is tied; take the earlier sample.
    let pair = extract(&b, &|| true)?;
    assert_eq!(pair.map(|f| f.pts_100ns), [3_750_000, 13_750_000]);
    let still = fixture(
        &dir.path().join("same.mp4"),
        "drawbox=x=0:y=0:w=iw:h=ih:color=red:t=fill",
    )?;
    assert!(extract(&still, &|| true).is_err());
    let cancel = std::cell::Cell::new(0);
    let ended = extract(&b, &|| {
        cancel.set(cancel.get() + 1);
        cancel.get() <= 2
    });
    assert_eq!(ended.err().unwrap().to_string(), "取帧已停止");
    Ok(())
}
