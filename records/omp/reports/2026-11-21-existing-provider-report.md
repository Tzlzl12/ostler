# 运行实例复用示例：完成报告

新增 [`existing_provider.rs`](../../../examples/existing_provider.rs)，入口见根 README 及 `examples/README.md`。仅用现有宿主 API 和固定包，无库或 guest 变更。[讨论记录](../discussions/2026-11-21-existing-provider.md)。

Linux 实跑 `scripts/cargo-safe run --offline --locked --example existing_provider`，退出 0。计划只启动 greeter，复用 ID 与先前启动的 formatter 一致（kernel 1，serial 4）。greeter 调用得到 `Hello, ADA!`，批次停止报告只列出 greeter；随后原 formatter 调用得到 `HELLO`，最终由宿主单独停止成功。未重编 guest，未运行全仓或跨平台测试。
