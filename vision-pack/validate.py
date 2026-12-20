"""Run calibration against the worker through the actual binary protocol."""
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import time

IMAGE = 3 * 224 * 224 * 4
VECTOR = 384 * 4
HEADER = struct.Struct("<4sQI")
RESPONSE = struct.Struct("<4sQIQ")


def run(folder, backend, payload):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP") if key in os.environ}
    if backend == "cuda":
        cache = Path(os.environ["LOCALAPPDATA"]) / "MuffinTidy" / "vision-kernels-v1"
        cache.mkdir(parents=True, exist_ok=True)
        env["CUDA_CACHE_PATH"] = str(cache)
    return subprocess.run(
        [folder / "muffin-vision.exe", backend], cwd=folder, env=env, input=payload,
        stdout=subprocess.PIPE, timeout=210 if backend == 'cuda' else 35
    )


def exercise(folder, cases, backend):
    ready = b"MTV1GPU\0" if backend == "cuda" else b"MTV1CPU\0"
    batches = [(0,), (3, 0, 1, 2), (2, 3), (0, 1, 3)]
    data = bytearray()
    for key, indices in enumerate(batches):
        data.extend(HEADER.pack(b"MTV1", key + 2**35, len(indices)))
        for i in indices:
            data.extend(struct.pack("<I", i))
            data.extend(cases[i][0])
    start = time.monotonic()
    result = run(folder, backend, data)
    result.check_returncode()
    output = result.stdout
    if output[:8] != ready:
        raise ValueError("worker backend mismatch")
    seen = 8
    for key, indices in enumerate(batches):
        magic, stamp, count, latency = RESPONSE.unpack_from(output, seen)
        seen += RESPONSE.size
        if (magic, stamp, count) != (b"MTV1", key + 2**35, len(indices)):
            raise ValueError("unexpected worker response")
        scores = []
        for i in indices:
            index, *values = struct.unpack_from("<I384f", output, seen)
            seen += VECTOR + 4
            dot = sum(x * y for x, y in zip(values, cases[i][1], strict=True))
            norm = math.sqrt(sum(x * x for x in values))
            cosine = dot / norm
            if index != i or not (abs(norm - 1) < 1e-5 and cosine >= 0.9999):
                raise ValueError(f"reference mismatch at sample {i}")
            scores.append(round(cosine, 7))
        print(f"{backend} batch={count} elapsed_us={latency} cosine={scores}")
    if seen != len(output):
        raise ValueError("unexpected worker output")
    print(f"{backend} wall time with startup and shutdown {time.monotonic() - start:.3f}s")


def malformed(folder, image):
    row = struct.pack("<I", 1) + image
    header = HEADER.pack(b"MTV1", 7, 1)
    bad_frames = [
        HEADER.pack(b"MTV2", 7, 1), HEADER.pack(b"MTV1", 7, 5), header[:7],
        header + row[:-1], header + row[:4] + struct.pack("<f", float("nan")) + row[8:],
        HEADER.pack(b"MTV1", 7, 2) + row + row,
    ]
    for payload in bad_frames:
        result = run(folder, "cpu", payload)
        if result.returncode not in (2, 5) or result.stdout != b"MTV1CPU\0":
            raise ValueError("malformed packet produced usable features")


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    data = Path(sys.argv[2]).read_bytes()
    n = IMAGE + VECTOR
    if len(data) != 4 * n or (folder / "reference.bin").read_bytes() != data[:n]:
        raise ValueError("missing reference cases")
    cases = [(data[i:i + IMAGE], struct.unpack_from("<384f", data, i + IMAGE)) for i in range(0, len(data), n)]
    exercise(folder, cases, "cpu")
    malformed(folder, cases[0][0])
    if (folder / "onnxruntime_providers_cuda.dll").exists():
        exercise(folder, cases, "cuda")
    else:
        rejected = run(folder, "cuda", b"")
        if not rejected.returncode or rejected.stdout:
            raise ValueError("CUDA requested without a provider must fail")
