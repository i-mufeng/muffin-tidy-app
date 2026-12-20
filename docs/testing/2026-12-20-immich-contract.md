# Immich 发布兼容性与隔离恢复记录

本轮只对自建、一次性测试实例发送合成媒体。真实服务器、个人照片、真实相册和个人密钥均未参与。普通媒体的写入许可由原生适配器固定，页面、数据库旧计划和版本字符串本身都不能直接打开写入。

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
| 禁用类型 | RAW、实况、Android 内嵌动态和华为双文件均未放行。JPEG 与 RAW 成组只发布 JPEG，旁车留本地。无法消除动态身份疑问时阻止整项 |

## 复测步骤与实测结果

1. 在空项目创建 Immich Server v4.0.0、PostgreSQL 19 + VectorChord 1.5.0 和 Valkey 9，媒体与数据库各用独立项目卷。只将服务端口映射到 127.0.0.1，不接外部图库。用临时测试账号建空私册，名称以 `Muffin-QA-` 开头。
2. 在同一进程为测试传入 `MUFFIN_TEST_IMMICH_PORT`、`MUFFIN_TEST_IMMICH_ALBUM`、`MUFFIN_TEST_IMMICH_KEY` 和合成短片 `MUFFIN_SYNTHETIC_CLIP`。可选 `MUFFIN_SYNTHETIC_FORMATS` 指向只含测试素材的目录，提供 `ordinary.heic`、`ordinary.mov`。不要将口令、令牌或账号资料写入脚本、日志或仓库。运行下方测试，检查两轮逐项回执。
3. 记录第一轮 JPEG 和 MP4 的资产、账号、可见性、正反向相册关系与下载原件 SHA-256。停止该项目的服务端，使用 PostgreSQL 自定义格式转储和媒体目录副本，在另一个全新项目的空数据库与空卷恢复。原实例保持停止。恢复后用 API 登录，两个资产 ID、所属账号、相册 ID、可见性、校验值及原件 SHA-256 均一致。重新绑定并选择另一私册，只补入册，没有重传。核对流程参见 [Immich 备份与恢复](https://docs.immich.app/administration/backup-and-restore/)。
4. 单独上传一段合成 MOV 并加入私册。先确认其在时间线、已完成元数据处理且属于一个相册。使用隔离实验脚本给另一张静图传入该 MOV 的 ID。首次读取及等待处理后，MOV 的可见性都变为 `hidden`，原相册关系仍存在，静图在时间线且反指原 MOV。另一段普通视频仍在时间线。这个实验说明关联操作会改动已有视频。正式客户端禁用此路径。未确认动态播放、内嵌格式及华为双文件的真机效果。
5. 另外创建临时单文件链接，核实类型、对象和所有者字段。用独立合成文件检查回收站命中。故障注入走离线模拟传输，覆盖权限变化、查重部分结果、429、上传响应丢失、迟到回执、预检中单项撤销、两册独立授权、重启和恢复旧快照。没有向生产实例执行故障注入。

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib isolated_publication -- --ignored --nocapture
cargo test --manifest-path ../muffin-tidy/Cargo.toml --locked -p tidy-catalog --test publish
```

## 使用边界

- 预演不向服务器发送照片或摘要。界面列出本次实际发送的成员，原片可能含 GPS。确认后才逐步认领。撤销不会删除已经上传的资产，已经认领的请求有可能完成。状态不明时先只读对账，缺少证据的项目转人工核对。
- 回执表示核验时的目标相册成员关系。检查与写入之间存在时间窗口，其他客户端仍可修改远端权限。任何异常都应先暂停发布，独立核实远端结果。
- 此次演练证明指定版本的隔离恢复路径。它不证明个人服务器已备份。若用户服务器从完整备份原样还原，版本历史、凭据和账号 ID 也可能原样恢复。服务维护前暂停发布，恢复后重新绑定和预演。本地恢复旧快照时旧授权自动失效。
- 正常版本不创建、删除或重命名相册，不修改共享范围，也不自动恢复回收站资产。先在 Immich 创建私册，再在本工具中按 ID 选择。遇到不支持的部署、权限或媒体类型，保留本地精选导出。
