# Minecraft 像素材质工作台

Windows 优先的 Minecraft Java 版像素材质编辑器。独立于 GTSH，不需要启动游戏就能对素材执行基本操作。

本仓库正在开发第一条完整流程：打开 PNG → 编辑或预览 AI 提案 → 检查像素差异和材质问题 → 明确保存。请用单独的素材副本做验证，不要以开发版替代备份。

## 项目结构

- `apps/desktop/`：Tauri 桌面外壳、React/TypeScript 界面和像素画布。
- `crates/texture-core/`：Rust 文档、素材校验、编辑和保存。
- `crates/texture-cli/`：独立 CLI 与本地 MCP 入口。
- `skills/minecraft-texture/`：供智能体使用的工作流。
- `fixtures/`：自制验证素材。不要提交游戏文件、用户原图或真实资源包。

## 实现原则

1. Rust 是文档的写入入口，画布只负责展示；候选修改不能直接覆写源文件。
2. PNG 与 `.png.mcmeta` 保持 Minecraft 的原生格式。保存前检测磁盘变化；不支持保真编辑的格式不得静默转换。
3. 区分完全重复、像素相同、时序相同和疑似混素；审计只报告有证据的问题，不自动删素材。
4. 静态或近似预览不等于 Forge 游戏渲染。实际物品 renderer 是后续可选集成，默认不启动游戏。