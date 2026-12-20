# Immich 发布兼容性与隔离恢复记录

本轮只对自建、一次性测试实例发送合成媒体。真实服务器、个人照片、真实相册和个人密钥均未参与。媒体写入许可由原生适配器固定，页面、数据库旧计划和版本字符串本身都不能直接打开写入。

## 已验证契约

| 项目 | 结果和门槛 |
| --- | --- |
| 版本 | Immich 4.0.0 正式版，featureLevel 5，prerelease 为 null。[上游 OpenAPI 固定提交](https://github.com/immich-app/immich/blob/5442733f593aea9b5e826e476fc23ec2e21408da/open-api/immich-openapi-specs.json)，下载文件 SHA-256 为 `66642ce25d2f16dfb57127c9faa3ee125404dbff088ea15d496933591e22aab6`。其他版本需重新验证 |
| 访问方式 | 正常程序只允许 HTTPS 基址，保留端口和挂载路径，不跟随重定向。仅 Rust 测试二进制可访问临时回环 HTTP 端口 |
| 最小权限 | 单独建立只含 `user.read`、`asset.read`、`asset.upload`、`partner.read`、`album.read`、`albumAsset.create`、`sharedLink.read` 的 API Key。多余、缺失和不可读的权限均不放行 |
| 身份 | 读取服务版本和版本历史、当前账号与 API Key 身份。将历史 ID 集与 Key ID 计算成部署标识，基址、账号、凭据引用和绑定修订另行比对。即使是同名相册，也只以用户确认的唯一 ID 为准 |
| 共享 | 对外伙伴列表为空，已有的本人私有相册只有一个 owner，两个共享标志都为假。资产需属于本人、未离线、未归档、未在回收站，权限及所有相册和单文件共享关系可核验。共享链接必须能解释类型、所有者和对象 ID |
| 普通照片和视频 | 合成 JPEG、PNG、HEIC、MP4、MOV 共 5 项。第一轮查重、上传缺件、资产核验、补入册、反查均通过。第二轮全数复用，无上传步骤。独立视频必须仍在时间线，普通静图不得带动态关系 |
| 命中与异步状态 | 协议查重用文件级 SHA-1。回收站样本返回 `reject / duplicate / isTrashed=true`。资产查询返回的 Base64 校验值需与计划相符，等待 `hasMetadata=true`，反查 `albums?assetId=…` 后才核验目标成员关系 |
| 双文件实况 | 合成 JPEG + MOV、HEIC + MOV、带同一标准 UUID 的 JPEG + MOV、JPEG + MP4 共 4 组。服务器只接收经确认的成员。先上传新视频，确认元数据完成、可见性、所有者、私有状态、摘要和无相册归属，再提交关联静图 |
| 内嵌动态 | 旧式 MicroVideoOffset 和 Google Motion Photo Directory 各 1 张 JPEG。只上传 JPEG。查重覆盖完整照片和 MP4 片段，服务端拆出的隐藏视频必须与片段校验值一致 |
| 不支持或需核对 | RAW 与侧车留在本地。拒绝不明内嵌布局、带 mpvd 的 HEIC/HEIF、冲突或无法定位的标识、命中独立资产或回收站的单个成员。不会自动降级为静图 |
| 本地观看 | 大图中按需播放，使用当前会话内的短期授权，校验资产版本、成员角色与原件 SHA-256。内嵌片段的字节 0 从视频起点算起。暂停并退出、切换或关闭后释放授权，服务端核验不依赖本机解码器 |

## 复测步骤与实测结果

1. 在空项目创建 Immich Server v4.0.0、PostgreSQL 19 + VectorChord 1.5.0 和 Valkey 9，媒体与数据库各用独立项目卷。只将服务端口映射到 127.0.0.1，不接外部图库。用临时测试账号建空私册，名称以 `Muffin-QA-` 开头。
2. 在同一进程为测试传入 `MUFFIN_TEST_IMMICH_PORT`、`MUFFIN_TEST_IMMICH_ALBUM`、`MUFFIN_TEST_IMMICH_KEY` 和合成短片 `MUFFIN_SYNTHETIC_CLIP`。可选 `MUFFIN_SYNTHETIC_FORMATS` 指向只含测试素材的目录，提供 `ordinary.heic`、`ordinary.mov`。不要将口令、令牌或账号资料写入脚本、日志或仓库。运行下方测试，检查两轮逐项回执。
3. 记录第一轮 JPEG 和 MP4 的资产、账号、可见性、正反向相册关系与下载原件 SHA-256。停止该项目的服务端，使用 PostgreSQL 自定义格式转储和媒体目录副本，在另一个全新项目的空数据库与空卷恢复。原实例保持停止。恢复后用 API 登录，两个资产 ID、所属账号、相册 ID、可见性、校验值及原件 SHA-256 均一致。重新绑定并选择另一私册，只补入册，没有重传。核对流程参见 [Immich 备份与恢复](https://docs.immich.app/administration/backup-and-restore/)。
4. 单独上传一段合成 MOV 并加入私册。先确认其在时间线、已完成元数据处理且属于一个相册。使用隔离实验脚本给另一张静图传入该 MOV 的 ID。首次读取及等待处理后，MOV 的可见性都变为 `hidden`，原相册关系仍存在，静图在时间线且反指原 MOV。另一段普通视频仍在时间线。这个实验说明关联操作会改动已有视频。正式客户端禁止用已存在的独立视频进行配对。
5. 另外创建临时单文件链接，核实类型、对象和所有者字段。用独立合成文件检查回收站命中。故障注入走离线模拟传输，覆盖权限变化、查重部分结果、429、上传响应丢失、迟到回执、预检中单项撤销、两册独立授权、重启和恢复旧快照。没有向生产实例执行故障注入。

6. 在独立私册预置一段同配对 UUID、内容不同的 MOV。用新测试私册发布上表 6 组动态媒体。6 张主图均入册，关联视频均已隐藏、无相册归属并完成元数据处理。再次预演和提交均复用，无上传步骤。另一次故意选用既有 MOV 时首步即转为人工核对。原 MOV 仍在时间线、保留原私册且无配对。
7. 用隔离测试账号从目标相册查询主图，逐项取 `livePhotoVideoId`，通过 `/assets/{id}/video/playback` 在 Edge 播放至结束。6 段合成 H.264 均为 1 秒，分别解码 8、8、8、8、13、14 帧。停止写入、转储 PostgreSQL 并复制媒体卷，在另一空实例恢复后重新核对相册和既有 MOV，6 段均再次播放到结尾。未测试用户服务器、真机拍摄样本和手机端 HEVC 播放。

动态回归用 `MUFFIN_SYNTHETIC_MOTION` 指向[合成样本脚本](../../scripts/new-motion-fixtures.ps1)创建的目录。先把 `standalone.mov` 单独上传到临时账号并加入一个与测试目标不同的私册，等元数据处理完成。测试本身只读取固定的合成文件名，沿用第 2 步的临时端口、密钥和相册变量。基线与恢复后的播放检查需另外执行。

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib isolated_motion_publication -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib isolated_publication -- --ignored --nocapture
cargo test --manifest-path ../muffin-tidy/Cargo.toml --locked -p tidy-catalog --test publish
```

## 配对标识与使用边界

[Immich 4.0.0 元数据任务](https://github.com/immich-app/immich/blob/5442733f593aea9b5e826e476fc23ec2e21408da/server/src/services/metadata.service.ts)会按配对标识搜索另一种媒体，可能隐藏找到的视频并将其从已有相册移除。普通查重无法排除同标识不同内容。

- 对能唯一定位的标准 UUID，使用原标识和这组两个原始 SHA-256 派生稳定的新 UUID。只在匿名暂存副本上做等长替换，重新解析元数据并核验摘要。预演显示哪些成员将变化，用户确认后才上传。原件、导出与备份不重写。副本仍可能含 GPS 和人物信息。
- 原始摘要与发布摘要分别查重。已存在完整配对时核对两端，确认可见性、成员类型、私有状态与目标相册。双件上传只完成一半时保留回执，先检查远端，客户端不会自动删除孤立项。升级后需重新核对旧绑定，再生成计划。

- 预演不向服务器发送照片或摘要。界面列出本次实际发送的成员，原片可能含 GPS。确认后才逐步认领。撤销不会删除已经上传的资产，已经认领的请求有可能完成。状态不明时先只读对账，缺少证据的项目转人工核对。
- 回执表示核验时的目标相册成员关系。检查与写入之间存在时间窗口，其他客户端仍可修改远端权限。任何异常都应先暂停发布，独立核实远端结果。
- 此次演练证明指定版本的隔离恢复路径。它不证明个人服务器已备份。若用户服务器从完整备份原样还原，版本历史、凭据和账号 ID 也可能原样恢复。服务维护前暂停发布，恢复后重新绑定和预演。本地恢复旧快照时旧授权自动失效。
- 正常版本不创建、删除或重命名相册，不修改共享范围，也不自动恢复回收站资产。先在 Immich 创建私册，再在本工具中按 ID 选择。遇到不支持的部署、权限或媒体类型，保留本地精选导出。
