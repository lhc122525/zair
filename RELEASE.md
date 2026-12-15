# 发布必读

对外打包/发布只有一个入口：`script/release`。**推 tag 即发布**，没有手动上传步骤。

## 一条命令发布

```bash
script/release            # 版本号自动 +1：minor 进位（1.7.0 → 1.8.0）
script/release --patch    # 只进 patch 位（1.7.0 → 1.7.1）
script/release 2.0.0      # 显式指定版本号（必须大于当前）
script/release --no-push  # 只改本地文件并 commit，不打 tag 不推送
```

脚本会依次：校验（main 分支、工作区干净、与 origin/main 同步、tag 不存在、
CHANGELOG 的 `## Unreleased` 下有条目）→ 把 Unreleased 条目落成
`## 版本 - 日期` 段落 → 升版本号 → 刷新 Cargo.lock → commit、打 tag、推送。
推送 tag 触发 `release.yml` 构建五平台并自动创建 GitHub Release。

## Windows 上怎么跑

最省事：**双击仓库根目录的 `release.cmd`**。它自动找 Git Bash、配好 cargo PATH
并执行 `script/release`。双击 = 直接发布（带推送）；要传参就在任意终端里
`.\release.cmd 2.0.0 --no-push`。

也可以手动在 Git Bash 里跑（`script/release` 是 bash 脚本，PowerShell/cmd
里直接敲没有任何效果）。这台机器 cargo 不在 Git Bash 默认 PATH，先导出再验证：

```bash
export PATH="/c/Users/69464/.cargo/bin:$PATH"
cargo metadata --no-deps --format-version 1 | grep -oE '"name":"zair","version":"[^"]*"'
# 应输出 "name":"zair","version":"当前版本号"，证明 workspace 继承生效
```

## 版本号只有一处源头

版本号写在**根 `Cargo.toml` 的 `[workspace.package] version`**，
`crates/zair/Cargo.toml` 用 `version.workspace = true` 继承。
不要把版本写回子 crate，也不要在别处再存一份。

读取方：`release.yml` 的 tag 校验和 `script/bundle-windows.ps1` 直接读根 `Cargo.toml`；
`crates/remote_server/build.rs` 用 `include_str` 解析根 `Cargo.toml` 的
`[workspace.package] version`；其余脚本（bundle-linux/freebsd、
`script/get-crate-version`）走 `cargo metadata` / `cargo bundle`，自动跟随继承。
给版本号加新的读取方时，一律指向根 manifest。

### 版本号与上游 tag 空间

上游 Zed 的历史 tag 在 origin 上占用了 v1.8.0-pre ~ v1.33.0-pre 的版本空间，
所以本 fork 的版本号**从 2.0.0 起步**（2026-12-15 决定）：下次发布用
`script/release 2.0.0` 显式指定，之后无参数 auto-bump 在 2.x 空间正常进位。
不要发布 1.8 以上的 1.x 版本号（会撞 origin 上已存在的上游 tag）。

## 发布前

- `.github/release/CHANGELOG.md` 的 `## Unreleased` 下写好用户可见条目（空则脚本拒绝发布）
- 已 push 到 origin/main

## 发布后

- 已装用户的自动更新器读 `api.github.com/repos/lhc122525/zair/releases/latest`，
  按资产名匹配，Release 创建即开始分发，无需其他操作。
- CI 挂了重发：强制移动已发布的 tag，不 bump 版本——
  `git tag -f vX.Y.Z && git push -f origin vX.Y.Z`
- 本地无 `gh` CLI；查 run 状态/日志用 `git credential fill` 取 token 调 GitHub API。

## 相关

- 上游 Zed 同步见 `docs/upstream-sync.md`，与发布流程互不影响。
