//! Independent image -> normalized pixels -> live worker comparisons.
use super::{
    encoder::{Backend, Pack, Worker},
    pixels::{Original, FLOATS},
};
use anyhow::{ensure, Context, Result};
use image::{codecs::jpeg::JpegEncoder, imageops, ImageEncoder, Rgb, RgbImage};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn sha(path: &Path) -> Result<String> {
    Ok(hex::encode(Sha256::digest(fs::read(path)?)))
}

#[test]
fn exif_6_rotates_non_square_jpeg_clockwise_before_resizing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let image = RgbImage::from_fn(451, 313, |x, y| {
        Rgb([(x / 2) as u8, (y / 2) as u8, if x < 226 { 0 } else { 255 }])
    });
    let mut jpeg = vec![];
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 94);
    // TIFF, one SHORT in IFD0: Orientation (0x0112) = 6.
    encoder.set_exif_metadata(vec![
        73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ])?;
    encoder.encode_image(&image)?;
    let path = dir.path().join("turn.jpg");
    fs::write(&path, &jpeg)?;
    let actual = Original::open(&path, &sha(&path)?)?.tensor()?;
    // Reuse the compressed pixels to avoid attributing JPEG losses to rotation.
    let decoded = image::load_from_memory(&jpeg)?.into_rgb8();
    assert_eq!(decoded.dimensions(), (451, 313));
    let expected = dir.path().join("upright.png");
    imageops::rotate90(&decoded).save(&expected)?;
    ensure!(
        actual == Original::open(&expected, &sha(&expected)?)?.tensor()?,
        "orientation did not match clockwise rotation"
    );
    // The blue channel originally distinguished left from right.
    assert!(actual[2 * 224 * 224 + 112] < 0.0);
    assert!(actual[3 * 224 * 224 - 112] > 0.0);
    Ok(())
}

#[derive(Deserialize)]
struct Sample {
    name: String,
    sha256: String,
    vector: Vec<f32>,
}

#[test]
#[ignore = "requires P9_PACK, P9_BACKEND and vision-pack/pixel_reference.py fixtures"]
fn pixel_reference_through_verified_original_and_live_worker() -> Result<()> {
    let root = PathBuf::from(std::env::var_os("P9_PACK").context("P9_PACK required")?);
    let backend = match std::env::var("P9_BACKEND").as_deref() {
        Ok("cpu") => Backend::Cpu,
        Ok("cuda") => Backend::Cuda,
        _ => anyhow::bail!("P9_BACKEND must be cpu or cuda"),
    };
    let pack = Pack::open(&root)?;
    let dir = tempfile::tempdir()?;
    let png = dir.path().join("first.png");
    RgbImage::from_fn(256, 256, |x, y| {
        Rgb([x as u8, y as u8, ((x + 3 * y) % 256) as u8])
    })
    .save(&png)?;
    let tensor = Original::open(&png, &sha(&png)?)?.tensor()?;
    let raw = fs::read(root.join("reference.bin"))?;
    ensure!(
        raw.len() == (FLOATS + 384) * 4 && tensor.len() == FLOATS,
        "unexpected fixture size"
    );
    let mut reference = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| f32::from_le_bytes(*v))
        .collect::<Vec<_>>();
    let unit = reference.split_off(FLOATS);
    for (i, (&a, b)) in tensor.iter().zip(reference).enumerate() {
        ensure!(
            (a - b).abs() <= 1e-6,
            "NCHW tensor mismatch at {i}, native={a}, HF={b}"
        );
    }
    let mut inputs = vec![tensor];
    let mut expected = vec![("first.png".to_string(), unit)];
    let fixtures = root
        .parent()
        .context("missing workspace")?
        .join("pixel-reference");
    let samples: Vec<Sample> = serde_json::from_slice(
        &fs::read(fixtures.join("hf.json")).context("run vision-pack/pixel_reference.py first")?,
    )?;
    let names = ["landscape.png", "portrait.png", "turn.jpg"];
    ensure!(samples.len() == names.len(), "reference cases missing");
    for (sample, name) in samples.into_iter().zip(names) {
        ensure!(sample.name == name, "unexpected reference order");
        inputs.push(Original::open(&fixtures.join(name), &sample.sha256)?.tensor()?);
        expected.push((sample.name, sample.vector));
    }
    let mut worker = Worker::launch(&pack, backend, &|| true)?;
    let outputs = worker.infer(inputs, &|| true)?;
    ensure!(
        outputs.len() == expected.len(),
        "incomplete worker response"
    );
    for (output, (name, truth)) in outputs.into_iter().zip(expected) {
        ensure!(
            output.len() == 384 && truth.len() == 384,
            "unexpected vector size"
        );
        let dot = |a: &[f32], b: &[f32]| {
            a.iter()
                .zip(b)
                .map(|(&x, &y)| f64::from(x) * f64::from(y))
                .sum::<f64>()
        };
        let cosine = dot(&output, &truth) / (dot(&output, &output) * dot(&truth, &truth)).sqrt();
        eprintln!("{backend:?} image={name} cosine={cosine:.9}");
        ensure!(
            cosine >= 0.999,
            "{name}: native image path disagrees with HF, cosine={cosine}"
        );
    }
    Ok(())
}
