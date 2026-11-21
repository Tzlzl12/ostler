# interaction 启动故障演示：完成报告

[讨论记录](../discussions/2026-11-21-interaction-startup-diagnostic.md)。`examples/interaction.rs` 增加固定案例的 `--low-memory` 入口，按 `ActivationFailed` 的结构化现场、首因、清理失败逐项展示。两个 README 已给出命令和预期退出状态。未修改库、插件和固定配置。

Linux 用 `scripts/cargo-safe build --offline --locked --example interaction` 构建后，在 `RUST_LOG=off` 下直接运行产物：无参数 stdout 为 `Hello, ADA!\n`，退出 0；`--low-memory` 完成准备，在驱动阶段报告 `formatter` 实例化失败、申请 1114112 字节内存及 0 项清理失败，未调用业务方法，stdout 为空，退出 1。未执行全仓或跨平台测试。
