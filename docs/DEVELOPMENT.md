# 开发

从仓库根运行。rust-toolchain.toml 固定开发工具链。Linux 需 C 编译器、pkg-config、Fontconfig、X11/XKB 或 Wayland，验证脚本另需 Python 3.11+、OpenSSL、curl；X11 交互依赖见 .github/workflows/ci.yml。CPUI 使用软件绘制。Desktop 链接 `aster-server` 库并默认自管本机主机，桌面安装包仍只有一个主可执行程序；独立 Server 与 Relay 可单独构建。服务打包还需要 aster-update，更新测试依赖它。

~~~sh
cargo fetch --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked -p aster-server -p aster-relay-server -p aster-update
PROFILE=release python3 tests/relay.py
PROFILE=release python3 tests/update.py
cargo install cargo-packager --version 0.11.8 --locked
scripts/package-linux.sh
~~~

桌面签名工具见[签名说明](SIGNING.md)。Android、iOS 和 HarmonyOS 的构建、测试与签名分别在对应独立仓库运行，请使用临时身份和隔离目录。

Mac 和 Windows 先 cargo build --release --locked -p aster-desktop，再使用 cargo packager --config Packager.toml --formats app,dmg 或 --formats nsis,wix。包内无需附加 `aster-server` 可执行文件。标识采用 GitHub 组织命名空间 io.github.neo-aster-ai.aster，独立域名和商店注册尚待核验。更新锁文件后执行 python3 scripts/licenses.py 重新生成 THIRD-PARTY.txt，并人工复核 UPSTREAM.txt 和缺失通知。版本需同步 Cargo.toml 和 Packager.toml。

版本标签触发的 Release 作业依赖 Linux 服务和桌面矩阵成功，scripts/bundles.py 检查版本一致性、打包服务并生成 SHA256SUMS。该作业创建 GitHub 草稿，签名和最终发布仍须验证。
