"""Generate independent end-to-end fixtures for Rust's ignored pixel_reference test.

After the CPU pack build, run this script with the assembly workspace as its
only argument. Then set P9_PACK to workspace/cpu or workspace/cuda and
P9_BACKEND to cpu or cuda. Run from the application root:
cargo test --manifest-path src-tauri/Cargo.toml --release --locked --lib pixel_reference -- --ignored --nocapture

Only synthetic inputs are processed. No files inside the package are changed.
"""
import io
import json
import os
from pathlib import Path
import sys

os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")
import numpy as np
import torch
from PIL import Image, ImageOps
from transformers import BitImageProcessor, Dinov2Model

from assemble import SOURCES, digest


def pattern(width, height):
    y, x = np.indices((height, width))
    # Asymmetric subject, distinct corners, gradients and sharp transitions.
    rgb = np.stack([x * 245 // width, y * 247 // height, (x + 2 * y) % 256], axis=-1)
    rgb[(x - width // 3)**2 + (y - height // 3)**2 < (min(width, height) // 7)**2] = [32, 160, 224]
    rgb[height // 2:3 * height // 4, width // 2:5 * width // 8] = [235, 115, 60]
    return Image.fromarray(rgb.astype(np.uint8))


def samples():
    yield "landscape.png", pattern(513, 341), {}
    yield "portrait.png", pattern(143, 197), {}
    exif = Image.Exif()
    exif[274] = 6
    yield "turn.jpg", pattern(451, 313), {"exif": exif, "subsampling": 0, "quality": 96}


def generate(work):
    source = work / "source"
    for name in ["config.json", "preprocessor_config.json", "model.safetensors"]:
        if digest(source / name) != SOURCES[name][1]:
            raise ValueError(f"unexpected source: {name}")
    target = work / "pixel-reference"
    target.mkdir(exist_ok=True)
    torch.set_num_threads(1)
    model = Dinov2Model.from_pretrained(
        source, local_files_only=True, use_safetensors=True, attn_implementation="eager"
    ).eval()
    processor = BitImageProcessor.from_pretrained(source, local_files_only=True)
    cases = []
    for name, sample, options in samples():
        path = target / name
        sample.save(path, **options)
        # Decode the exact bytes passed to Rust, including JPEG compression.
        with Image.open(io.BytesIO(path.read_bytes())) as raw:
            rgb = ImageOps.exif_transpose(raw).convert("RGB")
        pixels = processor(images=rgb, return_tensors="pt").pixel_values
        with torch.inference_mode():
            cls = model(pixels).last_hidden_state[0, 0]
            unit = torch.nn.functional.normalize(cls, dim=0)
        cases.append({"name": name, "sha256": digest(path), "vector": unit.tolist()})
    (target / "hf.json").write_text(json.dumps(cases, allow_nan=False), encoding="ascii")


if __name__ == "__main__":
    generate(Path(sys.argv[1]).resolve())
