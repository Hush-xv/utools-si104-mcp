# SDK

厂商 UTools-SI104 SDK 开发包 v1.0.5 的原样解压树。除本文件外，目录内容与官方 zip 逐文件相同，不做修改。

- 来源：https://www.lanmotion.com/downloads/ 的“C++ / Python / Rust 开发包”（Windows / Linux x64，4.3 MB）
- 原始 zip 的 SHA-256：`c1003959b652710f6896fbb4583645935be8d89145d275415a34285097b66e3c`，与官网标注一致
- 升级 SDK 时整目录替换，并更新上面的哈希

仓库内的使用方：

- `cli/`（Rust）以 path 依赖引用 `rust/`，链接时取 `runtime/windows-x64/lib/si104_sdk.lib`，运行时需要 `runtime/windows-x64/bin/` 下的两个 DLL。
- Python MCP server 的 wheel 在 `python/wheels/`，安装说明见仓库根目录的 README。
