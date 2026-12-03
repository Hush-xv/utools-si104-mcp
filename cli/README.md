# Rust CLI（预留）

语言选型已定 Rust（SDK 自带官方 `utools-si104` crate，安全绑定 29 个函数）。

- 官方 SDK zip 在 `../sdk/utools-si104-sdk-v1.0.5.zip`，构建时从其中取 `rust/` crate 作为 path 依赖
- 设计约束：工具层校验做薄（入口格式检查），语义类错误交给 DLL 报错透传，减少与 MCP 的第二真相源同步面
- 上轮实测数据：单发启动 1s→5ms；事务吞吐提升 <20%（USB 往返占大头）
