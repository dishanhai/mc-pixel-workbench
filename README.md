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

## 在 Windows 上运行

在仓库根目录运行 `cargo test --locked --workspace` 验证内核和 MCP。源码构建需要 Rust 工具链和 Node.js 24；桌面还需要 Windows C++ 构建工具与 WebView2。

```powershell
cd apps/desktop
npm ci
npm run tauri dev
```

在工作台中选择资源包目录。试用时建议先复制 `fixtures/sample-pack`，然后打开副本。画笔与橡皮只修改草稿，明确保存才改 PNG。

## Windows 安装包与自动打包

打开 [GitHub Actions → Package Windows x64](https://github.com/dishanhai/mc-pixel-workbench/actions/workflows/package-windows.yml)。推送到 `main` 会自动运行，也可以点 **Run workflow** 手动重打包。进入通过的运行，从 **Artifacts** 下载两份独立的压缩包：

- `mc-pixel-workbench-windows-x64-setup-attempt-*`：解压后是桌面工作台的 `*_x64-setup.exe`（NSIS）。
- `mc-pixel-cli-windows-x64-attempt-*`：解压后是可单独使用的 `mc-pixel.exe`，用于 CLI 与 MCP，不需要安装桌面工作台。

Actions 构建产物保留 30 天，不会自动发布或安装。正式发布包请见 [Releases](https://github.com/dishanhai/mc-pixel-workbench/releases)。桌面安装包未做代码签名，运行依赖 WebView2；该流程只面向 Windows x64。

如果需要从源码手动生成相同产物，在仓库根目录运行：

```powershell
cargo build --locked --release --target x86_64-pc-windows-msvc -p texture-cli
Push-Location apps/desktop
npm ci
npm run tauri build -- --ci --no-sign --target x86_64-pc-windows-msvc --bundles nsis -- --locked
Pop-Location
```

安装包在 `apps/desktop/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/`，独立 CLI 在 `target/x86_64-pc-windows-msvc/release/mc-pixel.exe`。

## 本地 MCP

```powershell
cargo build --locked -p texture-cli
.\target\debug\mc-pixel.exe mcp --headless 'D:\Minecraft\MyPack-Copy'
```

无界面模式独占资源包，默认只能预览或修改内存草稿；需要明确落盘时才加 `--allow-save`。请勿在 GUI 编辑时改用子目录绕过工作区锁。

二阶段在 Windows 支持桌面联动：打开要编辑的资源包目录，在工作台的 **MCP** 面板授权这个目录，再把下面的命令配置到客户端的本地 stdio MCP。

```powershell
.\target\debug\mc-pixel.exe mcp --desktop 'D:\Minecraft\MyPack-Copy'
```

客户端可以看当前草稿，并给一个材质发像素提案。提案显示在工作台的待审列表，只有用户能在桌面采纳、拒绝，并另行保存。关闭授权或切换项目后，旧客户端需重连；不会自动改用无界面模式。整包审计仍使用显式 `--headless`，先关闭这个目录在桌面的工作区。

详见 [MCP Skill](skills/minecraft-texture/SKILL.md) 和 [联动验收清单](docs/desktop-mcp-acceptance.md)。

[Windows 验收清单](docs/windows-acceptance.md) · [2.5 项目色板](docs/project-palette-v2.5.md)
