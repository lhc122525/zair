<p align="center"><a href="README.md">English</a> | 中文</p>

<div align="center">
  <img src="crates/zair/resources/app-icon.png" alt="Zair" width="128">
  <h1>Zair</h1>
  <p>快速的原生代码编辑器和智能体工作区。</p>
  <p>用 Rust 编写，开箱即用。</p>
  <p><a href="#下载"><strong>下载</strong></a></p>
</div>

---

Zair 是 [Zair](https://github.com/lhc122525/zair) 的品牌化分支。Zair 是一款用 Rust 编写的快速原生代码编辑器，界面简洁现代，并内置了编程智能体。Zair 是 [Zed](https://github.com/zed-industries/zed) 的分支，但已经和它有了很大的不同。

## 功能

- ⚡ **原生、快速。** 不用 Electron，也没有网页视图。使用 GPU 渲染。
- 🍃 **轻量。** 占用的内存比 VS Code 和 Zed 都少。查看[测试结果](https://github.com/lhc122525/zair/blob/main/docs/memory-benchmark.md)。
- 👾 **内置编程智能体。** 直接支持 Claude Code、Codex、OpenCode 和 Antigravity。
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

请看[文档](https://lhc122525.github.io/zair/zh/)。

## 构建

Zair 的构建方式和 Zed 一样。请看 [Zed 开发文档](https://zed.dev/docs/development)。

## 许可证

Zair 采用 GPL-3.0-or-later 许可证，标注的部分采用 Apache-2.0。请看 [LICENSE-GPL](./LICENSE-GPL) 和 [LICENSE-APACHE](./LICENSE-APACHE)。

## 致谢

感谢 Zed 团队打造了这样出色的编辑器并把它开源，也感谢 Zair 项目在这个分支上的工作。没有他们，就不会有 Zair。
