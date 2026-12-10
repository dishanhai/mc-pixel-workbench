# 动图编辑 3.0

- 底部「动画时间轴」点击播放步只更新预览；点击「编辑源帧 F#」才切换画布及「本图用色」。同一源帧重复出现时，改动该图块会影响所有引用它的播放步。
- 使用拖柄、Alt+方向键或左移/右移排序，支持复制、删除播放步和插入已存在的源帧。时长是正整数 tick；可设置某一步或恢复继承原始 frametime。20 TPS（每 tick 50 ms）仅为预览参考，客户端不模拟游戏插值。
- 「保存时序」只写 .png.mcmeta；主工具栏保存只写 PNG。时序和像素草稿都可跨本会话的材质切换保留；关闭或重载前会提示。预览可用同一绝对 tick 对比磁盘与草稿，一边播完不自动回绕。原始宽高、默认时长、插值及未知元数据字段保留；未修改的时序不重写。
- 「加空帧并另存」仅用于可写的单列 RGBA8 动画图。新增源帧位于图集末尾，但播放步插入选定位置之后；可以先画新增图块，再把当前像素与时序作为同目录的全新文件对保存。原文件和原草稿始终保留。若另一程序改过源 PNG 或元数据，会拒绝写入。若一个目标已存在，不覆盖它；第二次发布失败会尝试撤回本次新增的元数据，双文件发布不是文件系统事务。
- MCP 仍只有原来的工具。inspect_asset 的 animation 视图可区分时序和像素来自草稿或磁盘、读取当前步的继承/覆盖时长。MCP 不写 .mcmeta，不负责开启 Minecraft。
- 暂不支持从静态图创建动画、GIF 导入导出、给多列/RGB/索引色/16 位图追加源帧。

## 验证

```sh
cargo test --workspace --locked
cd apps/desktop
npm ci
npm test
npm run build
cd src-tauri
cargo test --locked
cargo build --locked --features tauri/custom-protocol
```

在项目根目录运行 `node scripts/check-timeline-ui.mjs`：使用独立 Chromium 配置运行生产前端，IPC 为夹具，覆盖播放与编辑独立、时长、排序、绝对 tick 对照、切换后草稿保留、只保存时序、另存冲突保留和画布唯一性。Rust 测试使用真实临时 PNG/sidecar，并单独验证磁盘边界。

Windows 实机冒烟：在项目根目录运行 `node scripts/check-timeline-native-windows.mjs`。启动刚构建的原生 EXE 与独立 WebView2，操作其文件选择器和时间轴，用副本校验真实 PNG 和元数据。脚本需在有 Windows 图形桌面的会话中运行。
