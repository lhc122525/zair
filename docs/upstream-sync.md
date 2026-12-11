# Upstream Zed 同步指南

我们的 fork 在 `initial` 提交与官方 Zed 分叉，**从不 merge 上游**，只做人工移植（历史里的
`Port changes from Zed x.y.z` 提交）。本指南说明如何对照上游、决定移植什么。

## 基础设施

- `upstream` remote：只读指向官方仓库，配置了 `blob:none` 部分克隆
  （提交和目录树全量，文件内容按需下载）。**永远不要 push 到 upstream，也不要 merge 它**。
- `script/UPSTREAM_VERSION`：记录当前移植基线（如 `v1.26.2`）。每次移植完成后更新它。
- `script/upstream-check`：一键检查入口（fetch + 报告 + 建议）。
- `script/upstream-diff`：对照工具，被 upstream-check 调用，也可单独细查。

## 日常流程

```bash
# 0. 一键检查（拉取上游 + 列出落后版本 + 各 crate 改动量 + 下一步建议）
#    推荐节奏：每次上游发版跑一次，扫一眼决定跟或不跟，不要积压
script/upstream-check
```

需要细看时再用分步命令：

```bash
# 1. 拉取上游最新（含 release 标签），偶尔做一次即可
git fetch upstream main --tags --force

# 2. 看落后了哪些版本 + 总体改动量
script/upstream-diff

# 3. 看某个版本相对基线改了什么（每个 crate 的文件数，* = 重点区域）
script/upstream-diff v1.27.0

# 4. 看两个版本之间的变化
script/upstream-diff v1.26.2 v1.28.0

# 5. 看具体某 crate 的实际 diff（首次会按需下载文件内容，稍慢）
git diff v1.26.2 v1.28.0 -- crates/gpui

# 6. 移植完成后更新基线
echo "v1.28.0" > script/UPSTREAM_VERSION
```

## 优先级判断

**必跟**（影响正确性/安全，port 成本再高也值得）：

- 安全修复：LSP、terminal、extension host、任务注入相关
- 数据损坏 / crash 修复：editor、project、buffer、fs、git
- 依赖中的已知漏洞升级（RustSecurity Advisory 涉及的）

**值得跟**（我们重度使用且改过相关代码）：

- `crates/gpui*` — UI 框架，我们有定制（touch 等），上游重构时需要适配
- `crates/editor`、`crates/project`、`crates/language` — 核心编辑体验
- `crates/git`、`crates/git_ui` — 回退/checkpoint 功能依赖的底层

**可跳过**：

- 官方 AI agent / 协作模块（`agent_ui`、`collab`、`channel` 等）— 我们已整体移除，
  自己实现了 `agent_chat` / `agent_harness`，上游迭代与我们无关
- 新增的我们不需要的功能性 crate（按需引入）

## 已知摩擦点

- 我们改过的上游文件（gpui touch、`zed.iss`→`zair.iss` 等改名）在对照 diff 中会显示为
  "上游改动"，实际 port 时需要人工甄别哪些适用。
- 间隔越久，一次 port 的 diff 阅读量越大。建议每个版本发布后至少跑一次
  `script/upstream-diff` 扫一眼，决定跟或不跟，不要积压。

## 跨版本 cherry-pick 记录

基线仍为 v1.27.0（`script/UPSTREAM_VERSION` 不动）。2026-12-11 对 v1.28.0–v1.32.0
做过一轮逐版本价值分析后，cherry-pick 了以下修复：

**已移植**：

- `2eb2928c15`（v1.28.0）不受信任 worktree 不再执行其任务钩子（安全洞，我们确实带着）
- `2529740084`（v1.28.0）gpui 实体 arena 别名 UB（Miri 发现，框架最热路径）
- `0bcde15048`（v1.29.1）带分屏 diff 的项目移动到新窗口时崩溃
- `779e9fc437`（v1.29.1）排除指向项目内的 symlink 时 worktree 索引损坏
- `10c56fa0c6`（v1.31.0）正则替换捕获组后跟非 ASCII 文本丢字（`第(\d+)回`→`第$1章` 只剩 `第`）
- `1ee5d079e0` + `65ca41bc48`（v1.32.0）settings_json CRLF panic + 深层短键遮蔽
- `1dcf2e7fab`（v1.32.0）git "可疑所有权"误报重构（GitAccess 移入 crates/git，trait 签名变更）
- `e4fa164225`（v1.32.0）FIFO 阻塞 worktree 扫描器与 git 任务的防护
- `fc04812408`（v1.30.2）resvg/usvg 0.46→0.49（SVG 过滤器崩溃，第三方输入）
- `f99c53f4f6`（v1.30.2）以打开路径方式启动时恢复上个会话（防数据丢失，Windows）

**验证后跳过**：

- `78f5d7446c`（v1.30.2）显示器切换崩溃——所修代码依赖上游 #65059 显示追踪，本 fork 没有，无法触发。
  将来若移植 #65059，需连同此修复一起、直接取修复后的形态。

**已知测试失败**（基线同样失败，与本轮移植无关）：

- `project --lib` 的 `git_store::tests::test_merge_base_status_uses_worktree_contents`
- agent_chat 约 19 个测试（fake-claude fixture 环境问题）

**下一轮候选**（价值已确认、未移植）：Windows 剪贴板 CRLF 归一、markdown 后台解析后不再整窗刷新、
文本截断保留 grapheme 簇（CJK）、git 自动 fetch、blanket IntoElement 与 repo_identity_path 两个
API 变更（拖久了会污染后续补丁）；渲染管线大改 + 布局持久化 + GPU 图集防泄漏需要先把
toolchain 升到 1.100 并单独安排一轮。
