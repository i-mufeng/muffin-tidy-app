# P9 并行负载 · Immich ML 图像编码

用另一个进程持续处理合成 JPEG，观察[桌面设备试验](../README.md)的吞吐、预览 P95 和显存变化。`load.py` 只读取指定目录中的四个文件。运行时不联网、不监听端口，不需要个人照片、Immich 地址或凭据。

脚本先校验 SHA-256，再用 Python AST 从固定版本的 Immich ML 中加载两个视觉编码类以及所需的图像处理函数。轻量适配层提供预先校验的配置、224×224 输入尺寸和一个 ONNX Runtime 会话。实际调用上游 `OpenClipVisualEncoder._load` 和 `BaseCLIPVisualEncoder._predict`，覆盖解码、缩放、裁剪、标准化、RN50 推理及向量序列化。测试范围不含 Immich 的 HTTP 服务、任务队列、模型管理或其他 ML 任务。

## 1. 准备独立目录

以下 PowerShell 命令均从桌面仓库根目录执行。使用 Windows x64、[CPython 3.12.10](https://www.python.org/downloads/release/python-31210/) 及一个新的仓库外目录。

```powershell
$root = Join-Path $env:TEMP ("muffin-immich-" + [guid]::NewGuid())
$inputs = Join-Path $root 'inputs'
$wheels = Join-Path $root 'wheels'
New-Item -ItemType Directory -Path $inputs, $wheels -Force
```

从以下固定版本链接取得原始文件，按第一列命名，放在 `$inputs` 下。保留源码换行及 JSON 原始字节，ONNX 需保存 153,198,322 字节的实际模型。请遵守上游许可，所有输入、依赖和日志均留在仓库外。

| 本地文件 | 上游原始文件 | SHA-256 |
| --- | --- | --- |
| `visual.py` | [Immich ML · clip/visual.py](https://raw.githubusercontent.com/immich-app/immich/57b42822b1d63d013e46cf47fe9d1dcaf47e54af/machine-learning/immich_ml/models/clip/visual.py) | `052acc7bcaa9942186ac27abf42a4ebebdb9545d67e0eb0d14f29edfb45af02b` |
| `transforms.py` | [Immich ML · transforms.py](https://raw.githubusercontent.com/immich-app/immich/57b42822b1d63d013e46cf47fe9d1dcaf47e54af/machine-learning/immich_ml/models/transforms.py) | `af736a33a66a0fe31e738c18da6bbe0fafa293c6222a17660d564a53cad8d03c` |
| `preprocess_cfg.json` | [Immich RN50 · visual/preprocess_cfg.json](https://huggingface.co/immich-app/RN50__openai/resolve/10a87ef1eb65fe2e662265f0c5a1396a76e5b49e/visual/preprocess_cfg.json) | `25776c8b24cdd79023eb7169d62661525dd8695b422638dcbc4535a6933082e3` |
| `rn50.onnx` | [Immich RN50 · visual/model.onnx](https://huggingface.co/immich-app/RN50__openai/resolve/10a87ef1eb65fe2e662265f0c5a1396a76e5b49e/visual/model.onnx) | `575572e01c15170df574e842f6bb3fa674a47659d3402f605cf3ac631ec077aa` |

## 2. 准备离线 Python 环境

从 [PyPI](https://pypi.org/) 或已审核的本地镜像准备对应平台的 wheel 及传递依赖，放在 `$wheels` 下。下面列出脚本核对的包版本。CPU 和 CUDA 环境分别创建，避免两种 ONNX Runtime 共用同一个模块目录。

- 通用包有 [numpy 1.26.4](https://pypi.org/project/numpy/1.26.4/#files)、[Pillow 11.1.0](https://pypi.org/project/pillow/11.1.0/#files)、[orjson 3.11.5](https://pypi.org/project/orjson/3.11.5/#files)。
- CPU 使用 [onnxruntime 1.23.2](https://pypi.org/project/onnxruntime/1.23.2/#files)。
- CUDA 使用 [onnxruntime-gpu 1.23.2](https://pypi.org/project/onnxruntime-gpu/1.23.2/#files)，另需 [cuBLAS 12.8.4.1](https://pypi.org/project/nvidia-cublas-cu12/12.8.4.1/#files)、[NVRTC 12.8.93](https://pypi.org/project/nvidia-cuda-nvrtc-cu12/12.8.93/#files)、[CUDA Runtime 12.8.90](https://pypi.org/project/nvidia-cuda-runtime-cu12/12.8.90/#files)、[cuDNN 9.8.0.87](https://pypi.org/project/nvidia-cudnn-cu12/9.8.0.87/#files)、[cuFFT 11.3.3.83](https://pypi.org/project/nvidia-cufft-cu12/11.3.3.83/#files) 及兼容的 NVIDIA 驱动。

```powershell
$device = 'cuda'  # CPU 场景改为 'cpu'
$venv = Join-Path $root "venv-$device"
py -3.12 -m venv $venv
if ($LASTEXITCODE) { throw "venv failed" }
$python = Join-Path $venv 'Scripts\python.exe'
$packages = @('numpy==1.26.4', 'Pillow==11.1.0', 'orjson==3.11.5')
if ($device -eq 'cuda') {
    $packages += @(
        'onnxruntime-gpu==1.23.2', 'nvidia-cublas-cu12==12.8.4.1',
        'nvidia-cuda-nvrtc-cu12==12.8.93', 'nvidia-cuda-runtime-cu12==12.8.90',
        'nvidia-cudnn-cu12==9.8.0.87', 'nvidia-cufft-cu12==11.3.3.83'
    )
} else {
    $packages += 'onnxruntime==1.23.2'
}
& $python -I -m pip install --disable-pip-version-check --no-index --find-links $wheels --only-binary=:all: @packages
if ($LASTEXITCODE) { throw "Check the local wheel set and its dependencies" }
```

## 3. 记录基线和并发结果

先在第二个终端根据[设备试验步骤](../README.md#可选设备试验)设置本机审核包 `P9_PACK` 和后端 `P9_BACKEND`。确认 `P9_PROXY` 未启用，先单独跑一次 `model_preview_load`，留下 `P9_DEVICE` 基线，并完成 Release 编译。

回到第一个终端启动 125 秒负载。允许设置 1 至 600 秒，按实际设备耗时调整。

```powershell
& $python -I -B -u tests/vision-bench/immich-load/load.py $device 125 --inputs $inputs |
    Tee-Object -FilePath (Join-Path $root "immich-$device.jsonl")
if ($LASTEXITCODE) { throw "Immich image encoding failed" }
```

等第一个终端出现 `"status": "running"` 后，立即在第二个终端执行同一条测试命令。首次 CUDA 预热可能超过一分钟，不计入负载时长。

```powershell
cargo test --locked --release --manifest-path src-tauri/Cargo.toml --lib vision::bench::model_preview_load -- --ignored --exact --nocapture
if ($LASTEXITCODE) { throw "Device benchmark failed" }
```

脚本循环处理 8 张程序生成的 1024×700 JPEG，质量 86，每次 1 张。算子内线程数为 2，算子间线程数为 1。每张须产生 1024 维有限且非零的向量，启动阶段还会验证两张不同图片的输出有差异。首选执行提供程序必须与请求相符，并禁用会话运行失败时的回退。该检查不对每个算子的设备分配作保证。

`running` 行给出提供程序、版本和时间。之后约每 5 秒报告累计张数、用时、每秒处理张数和 Unix 时间戳，`done` 行给出总计。确认第二个终端测试全程位于 `running` 和 `done` 之间，且并行编码计数持续上升。若提前结束、提供程序不符或进程报错，舍弃本轮并重新测量。记录两个进程各自的设备、驱动、耗时和同一设备基线。日志不包含图像或向量。
