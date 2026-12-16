<p align="center"><a href="README.md">English</a> | 中文</p>

<div align="center">
  <img src="crates/zair/resources/app-icon.png" alt="Zair" width="128">
  <h1>Zair</h1>
  <p>快速的原生代码编辑器和智能体工作区。</p>
  <p>用 Rust 编写，开箱即用。</p>
  <p><a href="https://lhc122525.github.io/zair/zh/"><strong>官网</strong></a> · <a href="#下载"><strong>下载</strong></a> · <a href="https://lhc122525.github.io/zair/zh/docs/"><strong>文档</strong></a></p>
</div>

---

Zair 是一款用 Rust 编写的快速原生代码编辑器和智能体工作区，界面简洁现代，内置编程智能体。它是 [Zed](https://github.com/zed-industries/zed) 的深度分支，拥有自己的品牌、定位和智能体工具链。

## 功能

- ⚡ **Rust 的性能，VS Code 的交互体验。** 不用 Electron，也没有网页视图。使用 GPU 渲染。
- 🍃 **轻量。** 占用的内存比 VS Code 和 Zed 都少。查看[测试结果](https://github.com/lhc122525/zair/blob/main/docs/memory-benchmark.md)。
- 🤖 **智能体，不碰终端。** 在内置聊天面板里直接驱动 Claude Code、Codex、OpenCode 和 Antigravity——不用切窗口，不用敲命令行。
- 🧩 **自带智能体也行。** 任意 ACP 兼容智能体，填一条启动命令即可接入；Gemini CLI、Kimi Code、Qwen Code、GitHub Copilot CLI、GLM Agent 等预设一键添加。
- 💬 **真正的智能体工作区。** 内嵌会话列表、斜杠命令、技能、MCP 工具、用量统计，以及每轮对话的**回退与分叉**——随时倒回或分支任何对话。
- 📎 **文件一步插入对话。** 在输入框敲 `@` 模糊搜索整个项目，任意文件或目录随手插进当前对话。
- 🔄 **定期同步 Zed。** 上游 Zed 的核心更新会定期移植进来，Zair 始终紧跟它所构建的编辑器内核。
- 🌍 **界面说你的语言。** 内置英文、简体中文、日本語，随时在帮助菜单里切换。
- ✨ **默认就好看。** 外观简洁现代，用起来也顺手。
- 🤫 **完全私密。** 无需账号，没有遥测。Zair 从不把你的使用数据发送到任何地方。

## 下载

在 macOS 和 Linux 上运行：

```sh
curl -fsSL https://lhc122525.github.io/zair/install.sh | sh
```

Windows 用户请下载[安装程序](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.exe)。

<details>
<summary>或者手动安装</summary>

- [macOS（Apple 芯片）](https://github.com/lhc122525/zair/releases/latest/download/Zair-aarch64.dmg)
- [macOS（Intel 芯片）](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.dmg)
- [Windows x86-64](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.exe)
- [Linux x86-64](https://github.com/lhc122525/zair/releases/latest/download/zair-linux-x86_64.tar.gz)
- [Linux AArch64](https://github.com/lhc122525/zair/releases/latest/download/zair-linux-aarch64.tar.gz)

更多内容请看 [INSTALL.md](https://github.com/lhc122525/zair/blob/main/docs/INSTALL.md)。
</details>

---

![Zair 截图](https://lhc122525.github.io/zair/screenshot.png)

## 文档

请看官网上的[文档](https://lhc122525.github.io/zair/zh/docs/)。

## 构建

Zair 的构建方式和 Zed 一样。请看 [Zed 开发文档](https://zed.dev/docs/development)。

## 许可证

Zair 采用 GPL-3.0-or-later 许可证，标注的部分采用 Apache-2.0。请看 [LICENSE-GPL](./LICENSE-GPL) 和 [LICENSE-APACHE](./LICENSE-APACHE)。

## 致谢

感谢 Zed 团队打造了这样出色的编辑器并把它开源，也感谢 Zair 所源自的上游项目的作者们。没有他们，就不会有 Zair。
