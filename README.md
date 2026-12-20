<div align="center">

<img src="./img/logo.png" alt="Muffin Tidy" width="128" />

# Muffin Tidy · 媒体文件整理工具

**一款 Windows 优先的照片 / 视频「快速筛选 · 去芜存菁」桌面应用**

扫描目录 → 识别图片、视频与实况 → 标记或移除 → 预演并复制所选文件

<br/>

![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![Vue](https://img.shields.io/badge/Vue-3-42b883?logo=vuedotjs&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-backend-CE412B?logo=rust&logoColor=white)
![TypeScript](https://img.shields.io/badge/TypeScript-6-3178C6?logo=typescript&logoColor=white)
![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6?logo=windows&logoColor=white)
![Release](https://img.shields.io/github/v/release/i-mufeng/muffin-tidy-app?label=release&color=blue)

</div>

---

## 保存原片与筛选进度

以下图库功能已在默认分支实现。现有 v0.2.3 下载包仍为临时工作集版本。体验图库需从默认分支构建 Windows 便携版。

首页的**本地图库**适合长期筛选。原来的「打开目录」和「从手机导入」仍进入临时工作集。两种模式都可离线使用，无需 GPU。默认不开网络服务。发布到 Immich 要逐批确认，HTTPS 加密备份仅在你绑定仓库并执行或启用计划后运行。

1. 选择「新建图库」，指定两个已有且互不嵌套的空目录。图库目录存放索引，原片目录存放受管副本。建议在本机 NTFS 卷使用，避免将活动索引放进同步目录。以后打开时重新选择这两个配套目录。
2. 在「接收原件」盘点独立的来源目录。核对候选、排除项、未知格式、异常和空间上限，再确认接收。取消保留已接收内容。若临时工作集已有筛选，使用标题栏「迁入图库」，等整批完成后单独核对拟迁入的决定。临时移除的文件也会参与盘点。设备导入只验证本地副本，请保留手机原件。
3. 在「浏览照片」核对实况、RAW 和侧车的分组。缺件先补齐，合并或确认分组会生成新版本。方向键移动，回车切换大图，空格切换精选，`K` 保留，`D` 剔除，`U` 退回待筛选，`F` 收藏，数字 `0–5` 评分，`Ctrl+Z` 撤销决定。剔除仅改变记录。勾选后操作可跨页，请先核对数量。
4. 在「本地导出」选择全查询、仅精选或勾选项，核对整组与仅主文件的区别。预演后确认复制。遇到版本、原件或目标变化时重新预演，已有文件不会被覆盖。
5. 在「备份与核验」选择另一块物理盘上的独立空目录，准备容纳全部原件和索引的空间。创建快照期间会占用图库会话。请将引导摘要另存，定期使用「脱机核验」及全新空目录做恢复演练。快照是明文副本，含照片和路径。仅本地封代不能证明异地保护。

详见 [P1 验收记录和恢复边界](docs/testing/2026-12-20-p1.md) 与 [7z 两代加密恢复演练](docs/testing/2026-12-20-p1-local-7z.md)。

## 挑选、发布与加密保护

图库 v3 首次打开旧库时会备份索引并升级。**先用旧版本封存整库，另存引导摘要。** 回退时在新的空目录恢复升级前快照，保留升级后的库以便核对新增内容。不要用旧程序写新库。

- **挑片**　在「相似与评分」分析当前筛选，展开组、并排放大、人工拆合或固定代表图。CPU 为默认选项，Windows 可选 D3D11。建议分与个人偏好不会代替精选决定。详见[本地分析与盲评](docs/design/2026-12-20-local-analysis-inbox.md)。
- **发布**　先在 Immich 创建本人私有相册，按[兼容表](docs/testing/2026-12-20-immich-contract.md)配置专用 API Key。在「发布到 Immich」核对账号、相册 ID、勾选范围和待发成员，确认后执行。已验证范围为 Immich 4.0.0 的普通照片与视频。动态媒体保留在本地。撤销不会删除已上传的文件。
- **保护**　「自动保护」支持独立磁盘和 HTTPS Restic REST 仓库。原件、剔除项和筛选记录一起保护。打开图库期间检查到期任务。先手动跑一代并验证，再打开计划。请把独立引导、受信摘要和仓库密码分开保存。详见[两代恢复演练](docs/testing/2026-12-20-protection.md)。
- **接收**　「无线收件箱」读取手机同步到本机的[完成清单和媒体](docs/design/2026-12-20-local-analysis-inbox.md)。Windows 的[设备分批接收](docs/testing/portable-stream.md)需显式试用，尚未通过真实手机验收。两条路径都不会清理设备。

自动保护需要固定版本的 Restic。**原片盘须留出容纳整库临时副本、索引和安全余量的空间。** 仓库的增量去重不能降低本地暂存所需的容量。空间不足时会暂停并提示重试。

可使用 PowerShell 7 从项目目录运行下方脚本，将已校验的官方程序放在 App 旁。目录参数改为实际便携版所在目录。已有官方压缩包时追加 `-Archive` 和压缩包路径即可离线安装。脚本不会替换不同版本的程序。

```powershell
./scripts/install-restic.ps1 -AppDirectory ./src-tauri/target/release
```

完整操作、测试结果和未覆盖环境见[图库 v3 交付记录](docs/testing/2026-12-20-catalog-v3.md)。

## 临时筛片与复制

1. 在首页选择「打开目录」，或在 Windows 上选择「从手机导入」。扫描结束后可以跳过缩略图预热，直接浏览。
2. 用方向键选中照片，按空格标记喜欢的作品。按 `D` 从当前工作集移除废片，磁盘上的原件保持不变。在「已移除」页按空格可恢复移除前的状态。
3. 只想复制精选时，先切到「已标记」，按 `E`，确认导出范围为「仅已标记」。「全部保留」包含未标记和已标记的条目，排除已移除的条目。
4. 选择已有的独立目标目录，勾选「预演」检查数量与失败项。确认后返回设置，取消勾选「预演」再执行。核对实际写入数量、失败项和警告，再处理备份。

**临时工作集只在本次会话保存筛选决定。** 刷新目录时，未检测到变化的条目会保留原有状态。返回首页、切换目录或退出程序会丢失临时记录。请提前迁入图库并确认决定，或导出所需文件。

<div align="center">
  <img src="./img/Demo-1.png" alt="主界面" width="80%" />
</div>

## 浏览与筛选

<table>
  <tr>
    <td width="50%"><img src="./img/Demo-2.png" alt="扫描分类" /></td>
    <td width="50%"><img src="./img/Demo-3.png" alt="网格浏览" /></td>
  </tr>
  <tr>
    <td align="center">扫描图片、视频和实况</td>
    <td align="center">网格按需加载缩略图</td>
  </tr>
  <tr>
    <td width="50%"><img src="./img/Demo-4.png" alt="大图浏览" /></td>
    <td width="50%"><img src="./img/Demo-5.png" alt="实况照片" /></td>
  </tr>
  <tr>
    <td align="center">大图预览</td>
    <td align="center">实况照片播放</td>
  </tr>
</table>

| 操作 | 网格 | 大图预览 |
| --- | --- | --- |
| 方向键 | 左右移动一项，上下移动一行 | 左或上浏览上一项，右或下浏览下一项 |
| 双击缩略图或 `Enter` | 打开大图 | — |
| 空格 | 标记或取消标记，在「已移除」中恢复 | 同网格 |
| `D` 或 `Delete` | 从工作集移除 | 同网格 |
| `Ctrl / ⌘ + Z` | 撤销上一步状态变更 | 同网格 |
| `Ctrl / ⌘ + 滚轮` | 调整缩略图大小 | — |
| `E` | 打开导出面板，刷新中或「已移除」页不可用 | — |
| `Esc` | — | 关闭大图 |

按钮或视频控件获得焦点时，部分按键会交给控件处理。扫描或刷新遇到读取警告时，请检查源目录和访问权限。刷新时，已知实况组的任一成员被占用、读取失败，程序会保留上次清单并提示重试。重新配对后，只要一个成员已移除，整组都会排除。仅部分成员已标记的实况组需要重新确认才会进入「仅已标记」范围。

### 识别与解码

- 递归扫描支持的扩展名，跳过以点开头的子目录和文件，以及 Windows 隐藏项和目录联接。优先读取照片拍摄时间或视频创建时间，无法获取时回退到文件修改时间。
- Apple 实况优先尝试通过元数据标识匹配。缺少标识时，符合条件的同目录同名图片和 MOV 或部分华为、荣耀 MP4 可配成一组。元数据缺失或有多个候选时，请核对分组。安卓动态照片可从带有效 XMP 偏移和 MP4 文件头的 JPEG 播放内嵌视频。
- 缩略图最长边 320 像素，大图预览最长边 2048 像素。后端最多并发处理两个图像任务，预览缓存保存在系统临时目录的 `mtidy-thumbs` 下。缓存可能包含敏感画面，退出后仍可能保留。
- Windows 上 HEIC 和 RAW 预览依赖 WIC 编解码器，视频缩略图依赖系统 Shell，视频播放取决于 WebView2 和系统支持的格式。缺少解码器时会提示预览失败或无法播放。请先用其他工具核实原件是否完好。

### Windows 手机导入

用 USB 连接手机，解锁并允许文件传输或信任电脑。选择设备后，程序会统计并复制设备可访问存储目录中的内容，**可能包含照片和视频以外的文件**。请先确认本机临时目录所在磁盘有足够空间。复制过程中可以请求取消，设备正在传输大文件时可能需要等待。

Windows 会核对复制状态和文件数量。媒体文件若为空，程序会报告导入失败。空的非媒体文件可以保留。此检查无法验证设备与本地副本的字节完全一致。

导入成功后，工作集读取 `%TEMP%\muffin-tidy-import\session-*` 中的副本。返回首页不会主动删除成功导入的文件。系统清理临时目录可能使副本丢失，请保留手机原件，另行完成持久备份。取消或导入失败时程序会尝试清理本次临时目录，清理失败时请留意提示。

## 导出与数据安全

<img src="./img/Demo-6.png" alt="导出面板" width="80%" />

- **目录和命名**　源目录与目标目录必须彼此独立。默认按年月归档，例如 `2025/07/Img-20250704101530-01.jpg`。图片、视频、实况分别使用 `Img`、`Vdo`、`Lpo` 前缀。关闭归档后平铺并保留原名，重名时可能增加序号。
- **去重范围**　开启智能去重后，批内按整组成员的 SHA-256 判断重复，目标侧只比较当前命名规则下的候选文件。目标中其他名字、其他目录里的相同内容仍可能再次复制。关闭去重时，冲突文件也会另取序号，已有文件不会被覆盖。
- **预演**　会读取源文件和候选目标文件，计算计划及跳过数量，不写入目标目录或导出日志。预演后磁盘空间、权限、文件内容仍可能变化。
- **完整性检查**　每个文件先复制到目标目录中的临时文件，读回校验后再落位。复制保留原始字节，包括 EXIF、XMP 和可能存在的位置数据。双文件实况按一项统计，实际可能复制两个文件。请避免其他程序同时写入目标目录。两次落位之间若中断，可能只写入一个成员。保留源文件，检查失败项，开启去重后用相同命名方式重试。支持删除挂起标记的 Windows 文件系统会在进程异常终止时回收仍带标记的暂存文件。突然断电、其他文件系统或提交前的短暂窗口仍可能留下 `.mtidy-*.partial`。程序不会批量清理这些文件。
- **日志隐私**　正式导出会尝试在目标根目录写入 `muffin-tidy-export-*.log`，记录操作和汇总。日志含本机源路径和目标路径。分享目录或同步网盘前，请检查日志和照片中的隐私信息。

## 开发与验证

Windows 开发环境需安装 Rust 稳定工具链、Visual Studio C++ 构建工具、WebView2、Bun 和 Node.js 22.12 或更新版本。以下命令在仓库根目录运行。

```powershell
bun install --frozen-lockfile
bun run tauri dev
```

| 命令 | 用途 |
| --- | --- |
| `bun run dev` | 启动 Vite 前端，默认端口 1420。普通浏览器没有原生文件和设备接口 |
| `bun run test` | 测试工作集状态、扫描进度及媒体请求队列 |
| `bunx playwright install chromium` | 为锁定的 Playwright 安装测试浏览器 |
| `bun run test:browser` | 自动启动 Vite，串行运行手机导入、大图库、扫描、工作集与导出浏览器测试 |
| `bun run build` | 运行 `vue-tsc --noEmit` 和 Vite 生产构建 |
| `cargo test --manifest-path src-tauri/Cargo.toml --locked --lib` | 运行 Rust 后端回归测试 |
| `bun run tauri build --no-bundle -- --locked` | 自动执行前端构建，并生成独立可执行文件 |

浏览器测试使用模拟的 Tauri IPC。对真实手机、系统解码器、WebView2 播放和磁盘吞吐量仍需进行原生验证。手动运行 [Release 工作流](./.github/workflows/release.yml) 只做回归与构建检查。推送匹配的版本标签才会发布通过检查的 Windows x64 便携版。

## 代码导航

| 路径 | 职责 |
| --- | --- |
| [src/stores/project.ts](./src/stores/project.ts) | Pinia 工作集、筛选状态、刷新和撤销 |
| [src/components](./src/components) · [src/composables](./src/composables) | 网格、大图、导出面板、键盘和媒体请求队列 |
| [lib.rs](./src-tauri/src/lib.rs) · [stream.rs](./src-tauri/src/stream.rs) | 原生命令、访问控制和视频范围读取 |
| [scanner.rs](./src-tauri/src/scanner.rs) · [livephoto.rs](./src-tauri/src/livephoto.rs) | 媒体扫描、元数据和实况识别 |
| [thumb.rs](./src-tauri/src/thumb.rs) · [portable.rs](./src-tauri/src/portable.rs) | 预览缓存和 Windows 手机导入 |
| [export.rs](./src-tauri/src/export.rs) | 导出计划、校验、复制和日志 |
| [docs/INDEX.md](./docs/INDEX.md) | 设计与开发文档 |
