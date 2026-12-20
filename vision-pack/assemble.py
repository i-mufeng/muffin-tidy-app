"""Isolated, manually invoked Windows x64 MTV1 pack builder."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile

BASE = Path(__file__).resolve().parent
SOURCES = json.loads((BASE / "sources.json").read_text("utf-8"))


def digest(file):
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def needed(backend):
    for name, values in SOURCES.items():
        if name.startswith("ort-") and name != f"ort-{backend}.whl":
            continue
        if name.startswith("nvidia_") and backend != "cuda":
            continue
        yield name, *values


def check(source, backend, download):
    source.mkdir(exist_ok=True, parents=True)
    for name, url, sha in needed(backend):
        path = source / name
        if download and not path.exists():
            subprocess.run(["curl.exe", "-fsSL", "--proto", "=https", "--retry", "2",
                            "--max-time", "3600", url, "-o", str(path)], check=True)
        if not path.is_file() or digest(path) != sha:
            raise ValueError(f"missing source or unexpected SHA-256 for {name}")


def unpack(source, backend, target):
    for name, _, _ in needed(backend):
        if not name.endswith(".whl"):
            continue
        with zipfile.ZipFile(source / name) as archive:
            found_dll = found_license = False
            for path in archive.namelist():
                leaf = path.split("/")[-1]
                if leaf.endswith(".dll"):
                    if "tensorrt" in leaf or ".alt." in leaf:
                        continue
                    found_dll = True
                elif leaf.lower() in ("license", "license.txt", "thirdpartynotices.txt"):
                    found_license = True
                    leaf = name.split("-")[0] + "-" + leaf
                else:
                    continue
                with archive.open(path) as src, (target / leaf).open("xb") as out:
                    shutil.copyfileobj(src, out, 1024 * 1024)
            if not found_dll or not found_license:
                raise ValueError(f"missing DLL or license for {name}")


def header(backend):
    return dict(protocol=1, model="dinov2-small", preprocess="dinov2-rgb224-v1",
                precision="fp32", ort="1.23.2", backend=backend)


def assemble(source, work, backend, target):
    target.mkdir(parents=True)
    for name in ["muffin-vision.exe", "model.onnx", "reference.bin"]:
        shutil.copyfile(work / name, target / name)
    shutil.copyfile(source / "LICENSE-dino.txt", target / "LICENSE-dino.txt")
    # Use canonical bytes even on Git checkouts with core.autocrlf enabled.
    notice = (BASE / "NOTICE.txt").read_text("utf-8").rstrip("\n") + "\r\n"
    (target / "NOTICE.txt").write_bytes(notice.encode("utf-8"))
    unpack(source, backend, target)
    files = {f.name: digest(f) for f in sorted(target.iterdir())}
    manifest = dict(**header(backend), files=files)
    (target / "manifest.json").write_bytes(
        (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("ascii"))


def verify(target, backend, expected):
    file = target / "manifest.json"
    actual = digest(file)
    if actual != expected:
        raise ValueError(f"unexpected manifest {actual}")
    manifest = json.loads(file.read_text("utf-8"))
    files = manifest.pop("files")
    if manifest != header(backend):
        raise ValueError("incompatible manifest")
    required = {"muffin-vision.exe", "model.onnx", "onnxruntime.dll", "reference.bin",
                "LICENSE-dino.txt", "NOTICE.txt", "ort-LICENSE", "ort-ThirdPartyNotices.txt"}
    if backend == "cuda":
        required.add("onnxruntime_providers_cuda.dll")
    if not required <= files.keys() or {p.name for p in target.iterdir()} != set(files) | {file.name}:
        raise ValueError("unexpected package contents")
    for name, sha in files.items():
        path = target / name
        if not path.is_file() or path.is_symlink() or digest(path) != sha:
            raise ValueError(f"invalid file {name}")
    print(f"{backend} MTV1 manifest verified: {actual}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["fetch", "build", "verify", "extend"])
    parser.add_argument("backend", choices=["cpu", "cuda"])
    parser.add_argument("workspace", type=Path)
    parser.add_argument("--digest", help="trusted manifest SHA-256 (verify or extend)")
    args = parser.parse_args()
    work = args.workspace.resolve()
    source, target = work / "source", work / args.backend
    if args.action == "verify":
        if not args.digest:
            parser.error("verification requires --digest from a trusted source")
        verify(target, args.backend, args.digest)
        return
    check(source, args.backend, args.action == "fetch")
    if args.action == "fetch":
        return
    if target.exists():
        parser.error(f"output already exists: {target}")
    if args.action == "extend":
        if args.backend != "cuda" or not args.digest:
            parser.error("extend requires cuda and the trusted CPU --digest")
        stage = work / "cpu"
        verify(stage, "cpu", args.digest)
    else:
        stage = work
        subprocess.run([sys.executable, BASE / "export_model.py", source, work], cwd=work, check=True)
        subprocess.run(["cl.exe", "/std:c++17", "/nologo", "/O2", "/MT", "/EHsc", "/W3",
                        "/Isource", "/Brepro", "/Fo:worker.obj", "/Fe:muffin-vision.exe",
                        BASE / "worker.cpp", "/link", "/Brepro", "/INCREMENTAL:NO"], cwd=work, check=True)
    assemble(source, stage, args.backend, target)
    verify(target, args.backend, digest(target / "manifest.json"))
    subprocess.run([sys.executable, BASE / "validate.py", target, work / "cases.bin"],
                   cwd=work, check=True)


if __name__ == "__main__":
    main()
