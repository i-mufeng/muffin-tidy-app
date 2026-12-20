# 可选 DINOv2 离线包

Windows x64 主程序不依赖 Python、CUDA、ORT 或本目录。用户手动准备完整包。构建工具的 `fetch` 会联网，应用和推理进程不会代为下载。模型仅为候选多样性提供特征，无法单独判断照片好坏。

## 手动构建

在 Visual Studio 2022 x64 Developer PowerShell、Python 3.12.10、MSVC 14.44.35207 环境，从本目录运行。选择工作区外的独立空目录，准备至少 12 GB 可用空间。下载和安装仅发生在准备构建环境时。已准备好源码和 wheel 后可离线导出和校验。

```powershell
$work = Join-Path $env:TEMP ("mtv-" + [guid]::NewGuid().ToString("N"))
python -m venv "$work/env"
$py = "$work/env/Scripts/python.exe"
& $py -m pip install --only-binary=:all: --require-hashes -r requirements.txt
& $py assemble.py fetch cpu $work
& $py assemble.py build cpu $work
& $py assemble.py verify cpu $work --digest 8023ea7a368654d73efb8a950aec3eab5f31ae8a4e3ff9bcc66bc6ceb02af423
```

每步检查退出码。构建先验证 [固定输入清单](sources.json)，再用本地 PyTorch 权重导出 opset 17、编译静态 C++ 子进程、生成扁平目录及按文件 SHA-256 清单，并通过真实管道校准。应使用独立交付的可信清单摘要校验完整包。构建机、编译器和数学库的变化可能造成摘要差异，此时需先独立复核来源、产物和参考误差，再更新应用固定值。校验失败时请更换全新目录，不覆盖工作包。

有相应授权和兼容驱动时可另行构建 CUDA 包。可运行 `build cuda` 从头导出，或用以下命令延用已验证 CPU 包和同一工作区的校准数据。

```powershell
& $py assemble.py fetch cuda $work
& $py assemble.py extend cuda $work --digest 8023ea7a368654d73efb8a950aec3eab5f31ae8a4e3ff9bcc66bc6ceb02af423
```

CUDA 包同样支持 CPU。经参考校验的 CUDA 包清单摘要为 `e76f911d9cd561a11f64ba4849e35d7d2eb7685b7346b3e5b19f816a751c9467`。两个包均由 [approved.txt](../src-tauri/src/vision/approved.txt) 固定。首次启动时 CUDA 驱动编译可能需要约两分钟，参考批次最长等待 210 秒。编译缓存位于 `%LOCALAPPDATA%\MuffinTidy\vision-kernels-v1`，其中不写图库向量。分发时只取 `$work/cpu` 或 `$work/cuda` 全目录。请勿把开发环境、原始权重或运行库提交到 Git。移除可选包前退出应用。

## 权重和运行时

- [Meta DINOv2 ViT-S/14](https://huggingface.co/facebook/dinov2-small/tree/ed25f3a31f01632728cabb09d1542f84ab7b0056) 使用 [Apache 2.0](https://github.com/facebookresearch/dinov2/blob/7764ea0f912e53c92e82eb78a2a1631e92725fc8/LICENSE)。权重 SHA-256 为 `ae1e99fcefd534ed978cdeb8326f08030c96e28b7a81ffcbc98a857c84d14be1`。导出时预计算 224 裁剪的位置编码，保留最终层 CLS，子进程检验形状与有限性后做 L2 归一化。
- [ONNX Runtime 1.23.2](https://github.com/microsoft/onnxruntime/tree/v1.23.2) 随包保留许可和第三方说明。按 [CUDA EP 兼容表](https://onnxruntime.ai/docs/execution-providers/CUDA-ExecutionProvider.html) 使用 CUDA Runtime 12.8.90、cuBLAS 12.8.4.1、cuDNN 9.8.0.87、cuFFT 11.3.3.83 和 NVRTC 12.8.93，详见各 wheel 内 NVIDIA 条款。驱动和 Windows VC++ x64 运行库由主机提供。CUDA 包用于本地验证，未审批分发权前不要发布。
- 首份参考输入为 256×256 图，坐标从左上 0 开始，RGB 依次为 x、y、(x+3y) mod 256。按[官方预处理](https://huggingface.co/facebook/dinov2-small/blob/ed25f3a31f01632728cabb09d1542f84ab7b0056/preprocessor_config.json)处理。校准集另含纯黑、纯灰和固定种子噪声。每项与未经改动的 HF 参考输出比较，要求余弦至少 0.9999，单位范数误差小于 1e-5。CPU 独立构建两次得到相同清单摘要，1、4、2、3 四批逐项对照通过。篡改文件或传入错误协议、截断、超量、重复索引、NaN 均拒绝。

## 端到端复测

构建 CPU 包后执行 `& $py pixel_reference.py $work`。该命令只读取已准备的本地模型，为横图、竖图和带 EXIF 方向的 JPEG 生成独立参考。返回仓库根目录后按 [Windows 复测步骤](../docs/testing/2026-12-20-p9-offline.md#复测记录) 运行 Rust 测试。另可执行 `& $py assemble.py verify cuda $work --digest e76f911d9cd561a11f64ba4849e35d7d2eb7685b7346b3e5b19f816a751c9467` 检查 CUDA 完整目录。

## MTV1

仅一个启动参数 `cpu` 或 `cuda`。运行库和模型从程序目录加载。父进程在启动前校验包，限定等待时间和重试次数。标准输入输出只传小端二进制，正常 EOF 退出，协议、初始化或推理错误非零退出。

- 就绪为 8 字节 `MTV1CPU\0` 或 `MTV1GPU\0`。
- 请求为 `MTV1`、u64 批次号、u32 数量（1–4），随后每项 u32 索引与 150528 个 FP32（NCHW）。
- 响应为相同批头加 u64 微秒耗时，随后每项 u32 原索引与 384 个 FP32。整批通过检验后才写出。
- `reference.bin` 为单份 raw FP32 输入加参考单位向量，不含头。开发目录的 `cases.bin` 含四份，复测可运行 `& $py validate.py "$work/cpu" "$work/cases.bin"`。
