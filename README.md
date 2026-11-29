# OpenSeeLion

简体中文 · [English](README.en.md)

OpenSeeLion 是一款面向 C 和 C++ 的开源 macOS IDE。在同一个窗口里打开已有的 CMake 工程、通过 clangd 导航源码，然后构建和运行选中的目标。

[快速上手](#快速上手) · [常用快捷键](#常用快捷键) · [本地开发](#本地开发) · [路线图](ROADMAP.md)

![OpenSeeLion 工作台，左侧显示双目标 CMake 工程的文件树，右侧打开 C++ 源码](docs/workbench.png)

## 快速上手

目前处于 `0.0.1` 开发阶段。本地 DMG 打包和桌面验收面向 Apple Silicon Mac。已有 DMG 时，打开它并将 OpenSeeLion 拖入 `Applications`。也可以从源码[生成安装包](#生成本地安装包)。

准备好 CMake、Ninja、C/C++ 编译器和 clangd。可以在 **Settings → Toolchain** 中指定本机工具的路径。Git 面板需要 Git，调试需要 `lldb-dap`。LLDB 的断点和单步界面已接入，macOS 上的端到端调试验收仍在进行。

1. 在欢迎页点 **Open…**，选择带根级 `CMakeLists.txt` 的项目目录。也可以从项目菜单直接选择该文件。首次打开时确认信任。
2. 在顶栏选择构建类型和可执行目标。默认使用 Debug，生成目录为 `cmake-build-debug`。
3. 点 **Run**。OpenSeeLion 先保存改动，按需重新配置 CMake，再用 Ninja 增量构建。构建成功后才启动目标。可以在底部的 **CMake**、**Build** 和 **Run** 面板逐一查看输出。

手边没有 CMake 工程时，可以复制仓库里的 [双目标样例](tests/fixtures/two-targets) 到临时目录，再从应用里打开。样例需要 CMake 3.20 或更新版本，可分别选择并运行 `alpha` 和 `beta`。

## 日常工作流

源码编辑支持自动保存、文件搜索和跨文件导航。clangd 使用当前已生效的 CMake 编译数据库。普通目录也可以打开和编辑，添加根级 `CMakeLists.txt` 后可在原项目中点击 **Enable CMake**。同一窗口可以切换多个项目。

在 **CMake** 输出面板中，可以重新加载配置或停止正在进行的加载。**Settings** 支持设置构建目录前缀、CMake 和 Ninja 参数、自动配置和重载时机。参数每行一个，`out/build` 之类的目录前缀会按构建类型生成 `out/build-debug` 或 `out/build-release`。运行工作目录默认是当前生成目录，可在 **Settings → Run** 中覆盖。

**Changes** 的目录树分别显示已跟踪改动和未跟踪文件，支持按文件或目录暂存、取消暂存，以及确认后从暂存区恢复未暂存改动。双击比较视图右侧可编辑工作区文件，也可逐块暂存已跟踪文本文件的改动。**Git** 面板提供提交历史。内置终端从项目根目录启动，每个项目可打开多个会话。**Appearance** 支持预览配色、字体、字号和行距。

## 常用快捷键

| 操作 | macOS |
| --- | --- |
| 随处搜索 | 双击 Shift |
| 转到文件／最近的文件 | ⇧⌘O／⌘E |
| 跳到声明／定义 | ⌘B／⌥⌘B |
| 从符号跳到定义 | 按住 ⌘ 点击 |
| 查找引用 | ⌥F7 |
| 跳转历史后退／前进 | ⌘[／⌘] |
| 构建项目 | ⌘F9 |
| 运行选中目标 | ⌃R |

## 本地开发

需要 macOS、Xcode 命令行工具、Node.js 22.12 或更新版本，以及稳定版 Rust。在仓库根目录执行：

```sh
npm ci
npm run tauri dev
```

[前端](src) 使用 React、TypeScript 和 CodeMirror 6。[桌面端](src-tauri) 使用 Tauri 2 和 Rust，负责文件、CMake、clangd、Git 和本机进程。贡献代码时，可用双目标样例复现改动，并运行相应检查。提交问题时，请附上 macOS 版本、复现步骤和相关输出。

```sh
npm run build
npm test
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

### 生成本地安装包

在已安装依赖的 Apple Silicon Mac 上，从仓库根目录运行：

```sh
./scripts/package-macos.sh
```

脚本将带时间戳的 DMG 写到 `src-tauri/target/release/bundle/dmg/`。使用 `--release` 可生成仅带版本号的本地包。

## 许可证

[MIT](LICENSE)
