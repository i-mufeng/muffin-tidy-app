"""Offline P9 interference workload using the pinned Immich ML image encoder."""

from __future__ import annotations

import argparse
import ast
import hashlib
import json
import logging
import os
import sysconfig
import time
from abc import abstractmethod
from contextlib import ExitStack
from functools import cached_property
from importlib.metadata import version
from io import BytesIO
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import orjson
from PIL import Image

IMMICH_REV = "57b42822b1d63d013e46cf47fe9d1dcaf47e54af"
MODEL_REV = "10a87ef1eb65fe2e662265f0c5a1396a76e5b49e"
SHA256 = {
    "visual.py": "052acc7bcaa9942186ac27abf42a4ebebdb9545d67e0eb0d14f29edfb45af02b",
    "transforms.py": "af736a33a66a0fe31e738c18da6bbe0fafa293c6222a17660d564a53cad8d03c",
    "preprocess_cfg.json": "25776c8b24cdd79023eb7169d62661525dd8695b422638dcbc4535a6933082e3",
    "rn50.onnx": "575572e01c15170df574e842f6bb3fa674a47659d3402f605cf3ac631ec077aa",
}
CUDA_PACKAGES = {
    "nvidia-cublas-cu12": "12.8.4.1",
    "nvidia-cuda-nvrtc-cu12": "12.8.93",
    "nvidia-cuda-runtime-cu12": "12.8.90",
    "nvidia-cudnn-cu12": "9.8.0.87",
    "nvidia-cufft-cu12": "11.3.3.83",
}


def prepare_runtime(device: str, stack: ExitStack):
    packages = {"numpy": "1.26.4", "Pillow": "11.1.0", "orjson": "3.11.5"}
    packages["onnxruntime-gpu" if device == "cuda" else "onnxruntime"] = "1.23.2"
    if device == "cuda":
        packages.update(CUDA_PACKAGES)
    for name, expected in packages.items():
        if version(name) != expected:
            raise RuntimeError(f"Expected {name}=={expected}, found {version(name)}")

    if device == "cuda" and os.name == "nt":
        root = Path(sysconfig.get_path("purelib")) / "nvidia"
        bins = [root / lib / "bin" for lib in ("cublas", "cuda_nvrtc", "cuda_runtime", "cudnn", "cufft")]
        for folder in bins:
            stack.enter_context(os.add_dll_directory(str(folder)))
        # Restrict the child process to its own CUDA libraries and system DLLs.
        os.environ["PATH"] = os.pathsep.join(map(str, [*bins, Path(os.environ["SystemRoot"]) / "System32"]))

    import onnxruntime as ort

    ort.disable_telemetry_events()
    return ort


def verified_inputs(root: Path) -> dict[str, bytes]:
    inputs = {}
    for name, expected in SHA256.items():
        path = root / name
        if name == "rn50.onnx":
            # Keep ORT's path-based loader so the 153 MB graph isn't retained twice.
            with path.open("rb") as stream:
                actual = hashlib.file_digest(stream, "sha256").hexdigest()
        else:
            inputs[name] = path.read_bytes()
            actual = hashlib.sha256(inputs[name]).hexdigest()
        if actual != expected:
            raise ValueError(f"SHA-256 mismatch for {name}")
    return inputs


def load_definitions(scope: dict, source: bytes, filename: str, names: set[str]):
    # Only the SHA-256 pinned definitions are compiled. Skip server imports and setup.
    tree = ast.parse(source, filename)
    definitions = {}
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.ClassDef)):
            definitions[node.name] = node
        elif isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name):
            definitions[node.targets[0].id] = node
    if missing := names.difference(definitions):
        raise ValueError(f"Missing {sorted(missing)} in {filename}")
    tree.body = [node for name, node in definitions.items() if name in names]
    exec(compile(tree, filename, "exec"), scope)


def make_encoder(session, inputs: dict[str, bytes]):
    class InferenceModel:
        def __class_getitem__(cls, _):
            return cls

        def _load(self):
            return session

    scope = {
        "__name__": "immich_load",
        "np": np, "Image": Image, "BytesIO": BytesIO, "orjson": orjson,
        "cached_property": cached_property, "abstractmethod": abstractmethod,
        "InferenceModel": InferenceModel, "VisualOptions": dict,
        "ModelType": SimpleNamespace(VISUAL="visual"),
        "ModelTask": SimpleNamespace(SEARCH="search"),
        "ModelSource": SimpleNamespace(OPENCLIP="openclip", MCLIP="mclip"),
        "json": json, "log": logging.getLogger("immich"),
    }
    load_definitions(scope, inputs["transforms.py"], "transforms.py", {
        "_PIL_RESAMPLING_METHODS", "resize_pil", "crop_pil", "decode_pil",
        "to_numpy", "normalize", "get_pil_resampling", "serialize_np_array",
    })
    load_definitions(scope, inputs["visual.py"], "visual.py", {
        "BaseCLIPVisualEncoder", "OpenClipVisualEncoder",
    })
    encoder = scope["OpenClipVisualEncoder"]()
    encoder.shape_policy = SimpleNamespace(dims=[(224, 224)])
    encoder.model_name = "RN50__openai"
    # Seed the upstream cached_property from the verified bytes.
    encoder.preprocess_cfg = json.loads(inputs["preprocess_cfg.json"])
    encoder.session = encoder._load()
    return encoder


def synthetic_jpegs() -> list[bytes]:
    y, x = np.indices((700, 1024))
    samples = []
    for k in range(8):
        rgb = np.stack(((x + k * 7) % 255, (3 * y + k) % 255, (x + 2 * y + k * 17) % 255), axis=-1)
        with BytesIO() as image:
            Image.fromarray(rgb.astype("uint8")).save(image, format="JPEG", quality=86)
            samples.append(image.getvalue())
    return samples


def report(**fields):
    print(json.dumps({**fields, "utc": time.time()}), flush=True)


def benchmark(encoder, provider: str, ort_version: str, seconds: float):
    samples = synthetic_jpegs()

    def predict(i):
        encoded = encoder._predict(samples[i % len(samples)], {})
        vector = np.array(orjson.loads(encoded))
        if vector.shape != (1024,) or not np.isfinite(vector).all() or np.linalg.norm(vector) < 1e-5:
            raise ValueError("Invalid RN50 embedding")
        return vector

    if np.allclose(predict(0), predict(1)):
        raise ValueError("Identical embeddings for distinct inputs")
    report(status="running", provider=provider, ort=ort_version, model="immich-app/RN50__openai",
           immich_rev=IMMICH_REV, model_rev=MODEL_REV, dimensions=1024)
    start = last = now = time.perf_counter()
    count = 0
    while now - start < seconds:
        predict(count)
        count += 1
        now = time.perf_counter()
        if now - last >= 5:
            report(count=count, duration=now - start, rate=count / (now - start))
            last = now
    report(status="done", provider=provider, count=count, duration=now - start, rate=count / (now - start))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", choices=["cpu", "cuda"])
    parser.add_argument("seconds", type=float)
    parser.add_argument("--inputs", type=Path, required=True)
    args = parser.parse_args()
    if not 1 <= args.seconds <= 600:
        parser.error("seconds must be between 1 and 600")
    with ExitStack() as stack:
        ort = prepare_runtime(args.device, stack)
        inputs = verified_inputs(args.inputs)
        provider = "CUDAExecutionProvider" if args.device == "cuda" else "CPUExecutionProvider"
        options = ort.SessionOptions()
        options.intra_op_num_threads = 2
        options.inter_op_num_threads = 1
        options.log_severity_level = 3
        session = ort.InferenceSession(args.inputs / "rn50.onnx", sess_options=options, providers=[provider])
        session.disable_fallback()
        if session.get_providers()[0] != provider:
            raise RuntimeError(f"Expected {provider}, got {session.get_providers()}")
        if session.get_inputs()[0].name != "image":
            raise ValueError("Unexpected RN50 graph input")
        session.normalizes_input = session.get_inputs()[0].type == "tensor(uint8)"
        session.for_shape = lambda shape: session
        benchmark(make_encoder(session, inputs), provider, ort.__version__, args.seconds)


if __name__ == "__main__":
    main()
