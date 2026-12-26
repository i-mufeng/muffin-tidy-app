# 文档索引

> 最后更新于 2026-12-26

## 目录结构

- [design/](./design/) - 设计文档（架构、方案、流程图）
- [testing/](./testing/) - 测试文档（测试用例、测试报告）
- [大图库扫描与预览响应性](./scan-responsiveness.md)

## 最近更新

| 日期 | 文档 | 说明 |
|------|------|------|
| 2026-12-26 | [大图库分组与并发预览复测](./testing/2026-12-26-grouping-preview.md) | 顺序与乱序 10 万资产、翻页一致性、统计失效及 CPU、CUDA、D3D11 实测 |
| 2026-12-26 | [v0.3.0 桌面端与 v0.2.0 核心仓稳定性复核](./testing/2026-12-26-stability-release.md) | 升级说明、红队回归、预览调度、压力测试及外部环境边界 |
| 2026-12-26 | [个人审美、静态融合与独立评估](./testing/2026-12-26-p12-personal.md) | P12 操作、训练和独立测试门槛、回退、红队与端到端验收 |
| 2026-12-20 | [动态照片复评与盲评](./testing/2026-12-20-p11-motion.md) | P11 支持范围、取帧与实际画面、撤帧重审、费用、五种合成格式与验证限制 |
| 2026-12-20 | [DeepSeek 静态复评](./testing/2026-12-20-p10-review.md) | P10 操作与限额、确认及撤销、合成试点和账单复测 |
| 2026-12-20 | [本地 AI 初筛与离线对照](./testing/2026-12-20-p9-offline.md) | P9 模型包、CUDA 回退、开发集对照和性能实测 |
| 2026-12-20 | [图库 v4 离线盲评与候选](./testing/2026-12-20-p8-offline.md) | P8 操作路径、冻结口径、红队复测、升级与恢复边界 |
| 2026-12-20 | [智能选片技术设计](./design/2026-12-20-ai-culling-design.md) | 分阶段方案。离线候选、DeepSeek 多图复评、动态关键帧、逐批确认、费用与个人审美学习 |
| 2026-12-20 | [智能选片分阶段实施计划](./design/2026-12-20-ai-culling-plan.md) | P8–P12 的跨仓分工、V01–V17 依赖、故障用例、盲评门槛与回退 |
| 2026-12-20 | [现有本地相似分组、偏好评估与无线收件箱](./design/2026-12-20-local-analysis-inbox.md) | 当前 S01–S03 的离线基线及 W01 目录交接约定 |
| 2026-12-20 | [Muffin Tidy 个人影像库技术设计](./design/2026-12-19-photo-library-design.md) | 以 CLI v0.1.7、App v0.2.3 重新核对现状、数据模型、发布授权及备份恢复 |
| 2026-12-20 | [影像库实施计划](./design/2026-12-20-photo-library-plan.md) | 跨仓对照样本、共享核心、本地可恢复图库、异地试点、精选发布、红队与回退条件 |
| 2026-12-20 | [桌面端与 CLI 稳定性复验](./testing/2026-12-20-stability.md) | 红队复现与修复、原生精选导出、强制中断恢复、跨平台验证范围 |
| 2026-09-29 | [手机直连修复与验证](./testing/phone-import-20260929.md) | 入口与状态接线、Windows 编译依赖、取消与复制失败、缓存安全及验收边界 |
| 2026-06-25 | [手机直连导入（MTP）详细设计](./design/2026-06-21-phone-direct-import-design.md) | 订正：§12.2 根因更正为 opener path 作用域为空集（拒一切路径，非「仅目录」）；新增 Rust 命令 `open_path_default` 修复「打开日志」按钮，去掉静默 catch，移除死权限 `opener:allow-open-path` |
| 2026-06-25 | [手机直连导入（MTP）详细设计](./design/2026-06-21-phone-direct-import-design.md) | 更新：移除 PoC（poc.rs / PoCDevicePanel.vue 及 lib.rs/HomeView.vue 全部引用），正式入口为其超集 |
| 2026-06-23 | [手机直连导入（MTP）详细设计](./design/2026-06-21-phone-direct-import-design.md) | 更新：§12 阶段 1 落地记录（取消/openPath 修复/错误细化/临时清理；PoC 移除暂缓） |
| 2026-06-21 | [手机直连导入（MTP）详细设计](./design/2026-06-21-phone-direct-import-design.md) | 新增：方案 B（Shell COM 枚举 + 复制到临时目录再扫描）详细设计与任务拆解 |
