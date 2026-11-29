# OpenSeeLion

[简体中文](README.md) · English

OpenSeeLion is an open-source macOS IDE for C and C++. Open an existing CMake project, navigate its code with clangd, and build and run a selected target from the same window.

[Quick start](#quick-start) · [Keyboard shortcuts](#keyboard-shortcuts) · [Local development](#local-development) · [Roadmap (Chinese)](ROADMAP.md)

![The OpenSeeLion workbench with a two-target CMake project on the left and a C++ source file open on the right](docs/workbench.png)

## Quick start

OpenSeeLion is in early development at version `0.0.1`. Local DMG builds and desktop testing target Apple Silicon Macs. If you already have a DMG, open it and drag OpenSeeLion into `Applications`. You can also [build a DMG from source](#build-a-local-dmg).

Have CMake, Ninja, a C/C++ compiler, and clangd available. Set their paths in **Settings → Toolchain** if needed. The Git panels require Git, and debugging requires `lldb-dap`. Breakpoint and stepping controls are available, with end-to-end debugger validation on macOS still in progress.

1. Click **Open…** on the welcome screen and select a project directory with a top-level `CMakeLists.txt`. You can also select that file directly from the project menu. Confirm that you trust the project when opening it for the first time.
2. Choose a build type and executable target in the toolbar. The default is Debug with a `cmake-build-debug` build directory.
3. Click **Run**. OpenSeeLion saves your edits, reconfigures CMake when needed, and runs an incremental build with Ninja. It launches the target after a successful build. The **CMake**, **Build**, and **Run** panels keep output from each stage available.

To try the IDE without an existing project, copy the [two-target sample](tests/fixtures/two-targets) to a temporary directory and open it in the app. The sample requires CMake 3.20 or later and provides two executable targets, `alpha` and `beta`.

## Daily workflow

The editor supports autosave, file search, and cross-file navigation. clangd uses the compilation database from the current CMake configuration. You can also open a plain folder for editing and choose **Enable CMake** in the same project after adding a top-level `CMakeLists.txt`. One window can hold multiple projects.

Use the **CMake** output panel to reload the configuration or stop an active reload. In **Settings**, you can set the build directory prefix, pass additional arguments to CMake and Ninja, and control automatic configuration and reloads. Enter one argument per line. A prefix such as `out/build` produces directories such as `out/build-debug` and `out/build-release`. Executables run from the current build directory by default. Set a different working directory in **Settings → Run**.

The **Changes** tree groups tracked changes and untracked files. Select files or directories to stage, unstage, or restore unstaged changes from the index after confirmation. Double-click the right pane of a working-tree comparison to edit the file. You can also stage individual hunks in tracked text files. The **Git** panel shows commit history. The integrated terminal starts at the project root and supports multiple sessions per project. **Appearance** lets you preview themes, fonts, font sizes, and line spacing.

## Keyboard shortcuts

| Action | macOS |
| --- | --- |
| Search Everywhere | Press Shift twice |
| Go to File / Recent Files | ⇧⌘O / ⌘E |
| Go to Declaration / Definition | ⌘B / ⌥⌘B |
| Go to Definition from a symbol | ⌘-click |
| Find References | ⌥F7 |
| Navigate Back / Forward | ⌘[ / ⌘] |
| Build Project | ⌘F9 |
| Run Selected Target | ⌃R |

## Local development

You need macOS, the Xcode command-line tools, Node.js 22.12 or later, and a stable Rust toolchain. Run these commands from the repository root.

```sh
npm ci
npm run tauri dev
```

The [frontend](src) uses React, TypeScript, and CodeMirror 6. The [desktop backend](src-tauri) uses Tauri 2 and Rust to handle files, CMake, clangd, Git, and local processes. When contributing, use the two-target sample to reproduce your change and run the relevant checks. When reporting a problem, include the macOS version, steps to reproduce it, and relevant output.

```sh
npm run build
npm test
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

### Build a local DMG

On an Apple Silicon Mac with the dependencies installed, run the packaging script from the repository root.

```sh
./scripts/package-macos.sh
```

The script puts a timestamped DMG in `src-tauri/target/release/bundle/dmg/`. Pass `--release` to use only the version number in the local package name.

## License

[MIT](LICENSE)
