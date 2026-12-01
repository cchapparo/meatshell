# macOS 本地编译

本机需要 Rust/Cargo 和 Xcode 或 Command Line Tools。无需 GitHub Actions。

在仓库目录打开终端，开发时直接编译运行：

```sh
cargo run --locked --bin meatshell
```

生成经过优化的正式版可执行文件：

```sh
cargo build --locked --release --bin meatshell
./target/release/meatshell
```

一条命令编译并生成 macOS ZIP 和 DMG：

```sh
python3 scripts/build-macos.py --dmg
```

默认输出到 `~/Downloads/MeatShell-Local/`。每次覆盖同名安装包，避免产生一堆难以区分的目录。`BUILD-INFO.txt` 记录提交号、构建时间和架构，`SHA256SUMS.txt` 记录文件校验值。应用包的 Info.plist 也包含构建提交和时间。

ZIP 解压后得到 `meatshell.app`；或打开 DMG，把应用拖入“应用程序”目录替换旧版。已运行的窗口仍使用旧程序，需要正常退出并重新打开才能使用新版本。

需要快速测试打包流程时使用 `--debug`；需要另存构建时使用 `--output /指定目录`。开发版和正式版默认输出同名文件，当前类型可在 `BUILD-INFO.txt` 查看。

构建使用本机架构：Apple 芯片 Mac 生成 arm64 包，Intel Mac 生成 x86_64 包。脚本会做本地临时签名、版本及 ZIP 完整性检查；DMG 还会进行镜像校验。它不会做 Apple 公证、自动安装或退出正在运行的应用。

Windows 版需要 Windows 编译环境；在 Mac 上构建 Windows 涉及额外的交叉编译工具链，此脚本仅处理 macOS。
