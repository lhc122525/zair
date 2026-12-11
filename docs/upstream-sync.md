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
