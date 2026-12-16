<p align="center">English | <a href="README.zh-CN.md">中文</a></p>

<div align="center">
  <img src="crates/zair/resources/app-icon.png" alt="Zair" width="128">
  <h1>Zair</h1>
  <p>The fast, native code editor and agent workspace.</p>
  <p>Written in Rust. Batteries included.</p>
  <p><a href="https://lhc122525.github.io/zair/"><strong>Website</strong></a> · <a href="#download"><strong>Download</strong></a> · <a href="https://lhc122525.github.io/zair/docs"><strong>Docs</strong></a></p>
</div>

---

Zair is a fast, native code editor and agent workspace written in Rust, with a clean, modern design and coding agents built in. It is a fork of [Zed](https://github.com/zed-industries/zed) that diverges heavily from it, with its own identity, branding, and agent tooling.

## Features

- ⚡ **The performance of Rust, the comfort of VS Code.** No Electron or webviews. Renders on the GPU.
- 🍃 **Lightweight.** Lower memory footprint than VS Code and Zed. See [benchmarks](https://github.com/lhc122525/zair/blob/main/docs/memory-benchmark.md).
- 🤖 **Agents, not terminals.** Drive Claude Code, Codex, OpenCode, and Antigravity from a built-in chat panel — no window switching, no juggling CLIs.
- 🧩 **Bring your own agent.** Add any ACP-compatible agent with a single command — presets for Gemini CLI, Kimi Code, Qwen Code, GitHub Copilot CLI, and GLM Agent are ready to go.
- 💬 **A real agent workspace.** Embedded session list, slash commands, skills, MCP tools, usage tracking, and per-turn **rollback & fork** — rewind or branch any conversation.
- 📎 **Files, one keystroke away.** Type `@` in the composer to fuzzy-search your project and drop any file or folder straight into the conversation.
- 🔄 **Synced with Zed, regularly.** Core updates from upstream Zed are ported in on a regular basis, so Zair keeps tracking the fast-moving editor core it's built on.
- 🌍 **In your language.** English, 简体中文, and 日本語 out of the box — switch any time from the Help menu.
- ✨ **Beautiful by default.** Clean, modern look with a delightful UX.
- 🤫 **Completely private.** No account or telemetry. Zair never sends your usage data anywhere.

## Download

On macOS and Linux, run:

```sh
curl -fsSL https://lhc122525.github.io/zair/install.sh | sh
```

Or with [Homebrew](https://brew.sh) on macOS:

```sh
brew install lhc122525/zair/zair
```

For Windows, download the [installer](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.exe).

<details>
<summary>Or install manually</summary>

- [macOS (Apple Silicon)](https://github.com/lhc122525/zair/releases/latest/download/Zair-aarch64.dmg)
- [macOS (Intel)](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.dmg)
- [Windows x86-64](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.exe)
- [Linux x86-64](https://github.com/lhc122525/zair/releases/latest/download/zair-linux-x86_64.tar.gz)
- [Linux AArch64](https://github.com/lhc122525/zair/releases/latest/download/zair-linux-aarch64.tar.gz)

See [INSTALL.md](https://github.com/lhc122525/zair/blob/main/docs/INSTALL.md) for more.
</details>

---

![Zair screenshot](https://lhc122525.github.io/zair/screenshot.png)

## Docs

See the [documentation](https://lhc122525.github.io/zair/docs) on the website.

## Building

Zair builds the same way Zed does. See the [Zed development docs](https://zed.dev/docs/development).

## Licensing

Zair is licensed under GPL-3.0-or-later with Apache-2.0 components where marked. See [LICENSE-GPL](./LICENSE-GPL) and [LICENSE-APACHE](./LICENSE-APACHE).

## Acknowledgements

Thanks to the Zed team for building an excellent editor and releasing it as open source, and to the authors of the projects Zair descended from. Zair would not exist without them.
