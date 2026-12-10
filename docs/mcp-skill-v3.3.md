# 3.3：材质 MCP 与 Skill

日常入口是已打开材质包的桌面工作台。AI 可以看源图、检查候选并提案；桌面用户决定是否采纳和保存。工具名不表示权限：桌面模式的 `commit_edit` 只查回执。断开、超时或换工作区都不是改走独占模式的理由。

| 用户要做什么 | 用哪些工具 | 怎么读结果 |
| --- | --- | --- |
| 看一张图或一帧 | `list_assets` 确认资源 ID，`inspect_asset` 查看元数据、局部图或色板 | 零基源帧号不是播放步骤；离线裁图不是游戏渲染。 |
| 查边界、重复、透明像素 | `audit_assets`，必要时结合 `inspect_asset` | 桌面只查所选资源或其提案，不声称扫描完整包。区分已检查、不可用和建议。 |
| 改几个像素 | 查最新修订，`propose_edit`，再查 diff 及回执 | 候选未应用。只在用户采纳后称为草稿；另存副本不等于原件已保存。 |

**多列图集实例。** 4×6 源图包含四个 2×3 源帧。F2 的左上角是源图 (0,3)，F3 的左上角是 (2,3)。即使播放表两次引用 F3 而完全不引用 F2，也不能把 F2 误报为不存在，或把两个 F3 算成两个改动。跨帧提案以源图坐标发送；预览截断时只描述实际看到的部分。

**回执核验。** 对齐模式、会话、资源、提案与修订。候选、采纳、原件保存分开报告；仅收到请求、预览、导出副本或应用到草稿都不证明写回原件。收到旧会话或陈旧修订错误时重新检查；超时先查候选，不能直接重发。

`list_assets` 返回 `sessionId` 和 `capabilities`；桌面 `capabilities.commitMode` 是 `status_only`。提案的 `diff.sourceFrames` 是全部受影响的物理源帧编号；`diff.pixels` 只是有上限的坐标样本。用 `appliedRevision` 确认哪一版进入草稿，用 `sourceSaveRevision` 确认工作台实际保存过哪一版。若两者不同，不得把后续保存说成原样保存了 AI 提案；历史 `saved: true` 也不能替代对当前源图的检查。

**本地复测。** 从仓库根执行以下命令；脚本在临时副本上启动两个独占权限场景，不需要更改真实材质包：

```powershell
cargo build --offline -p texture-cli
node scripts/smoke-mcp.mjs target/debug/mc-pixel.exe fixtures/sample-pack assets/workbench/textures/block/lumen_lamp.png
```

这个检查经过真实 stdio 进程，覆盖工具发现、提案、草稿、禁止未授权写盘、授权副本保存、恢复读取与外部变更冲突。它不覆盖桌面按钮、真实 Minecraft 或所有材质审计项目。桌面连接应使用 `mc-pixel mcp --desktop <workspace-root>`；不附加 `--allow-save`。
