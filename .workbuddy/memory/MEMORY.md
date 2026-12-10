# 项目长期记忆 — Wu 编辑器

## 项目身份

- 仓库：`D:/work/2099/me/Wu`，远程 `https://github.com/lhc122525/wu.git`（fork 自 dstrml/wu，上游 Zed）
- 定位：Rust 编写的原生代码编辑器 + 内置编程智能体工作区（无 Electron/webview，GPU 渲染）
- 许可：GPL-3.0-or-later，部分组件 Apache-2.0
- 追踪上游 Zed 版本：`script/UPSTREAM_VERSION` = v1.26.2（通过 "Port changes from Zed x.y.z" 提交同步上游）

## 技术栈与架构

- **Workspace**：339 个 crate，单一 Cargo workspace，Rust 1.97.1（rust-toolchain.toml）
- **UI 框架**：GPUI（自研），平台层 `gpui_windows` / `gpui_macos` / `gpui_linux`，渲染 `gpui_wgpu`
- **应用外壳**：`crates/wu`（main.rs + wu/ 子模块：quick_action_bar、open_listener、remote_debug 等）
- **Wu 特有核心**（相对 Zed 的主要差异）：
  - `crates/agent_harness`（~27k 行）：智能体适配层。`Harness` trait + `HarnessId` 枚举（ClaudeCode / Codex / Opencode / Antigravity），统一抽象模型目录、权限模式、推理档位、沙箱等级、steering 中途干预。
    - 子目录：`claude/`、`codex/`、`opencode/`、`acp/`（Agent Client Protocol 通用层）、`jsonrpc.rs`、`executable.rs`（可执行文件发现）、`catalog.rs`（模型目录）、`usage.rs`（用量统计）
  - `crates/agent_chat`：对话式交互 UI，chat_view/ 子模块含 composer、todo_panel、diff_view、attachments、queue_panel、search、persistence
  - `crates/wu_actions`、`crates/wu_env_vars`：Wu 专用动作与环境变量
- 通信方式：Wu 以**子进程 + JSON-RPC / ACP** 方式驱动外部 CLI，不内嵌模型
- 其他 crate 群：editor / rope / tree-sitter(grammars) / language_tools / lsp / dap(调试器) / extension / terminal / git_ui / settings / i18n

## 开发规范（源自 AGENTS.md，必须遵守）

- 优先级：正确性与清晰度 > 性能
- 禁止 `unwrap()`，用 `?` 传播错误；禁止 `let _ =` 静默丢弃错误（用 `?` / `.log_err()` / `match`）
- 不写总结代码的注释，只写解释「为什么」的注释
- 少建小文件，优先在既有文件实现；禁止 `mod.rs` 路径（用 `src/some_module.rs`）
- 新 crate 用 `[lib] path = "...rs"` 指定库根，不用 `lib.rs`
- 变量名用完整单词，禁止缩写（如不用 `q` 表示 queue）
- 异步 clone 用变量遮蔽（shadowing）限定作用域
- 构建/检查用 `./script/clippy` 而非 `cargo clippy`（Windows 有 `.ps1` 变体）
- GPUI 测试中的超时用 `cx.background_executor().timer(...)`，不要用 `smol::Timer::after`，否则 `run_until_parked()` 不生效
- 避免未经请求的"创意性"改动
- PR 标题：大驼峰祈使句、不用 conventional commit 前缀、可选 crate 名前缀、结尾不带标点；正文末尾必须有 `Release Notes:` 段（`- Added/Fixed/Improved ...` 或 `- N/A`，标题后空一行）
- 不要在功能开发过程中直接改 AGENTS.md 规则；发现新模式时在 PR 描述里加 "Suggested rules additions" 标题

## 本地环境

- 项目配置目录 `.wu/`：`settings.json`（格式化器 prettier、Rust 任务默认跑 `wu`、只读规则含 target/**/*.rs 和 *.lock）、`debug.json`（CodeLLDB 调试配置）
- 构建产物：`cargo build -p wu --bin wu`
- 平台：Windows，用户为中文输出，偏好结构化表格与诊断式呈现
