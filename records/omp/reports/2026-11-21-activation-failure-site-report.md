# 批量启动失败定位：完成报告

[讨论记录](../discussions/2026-11-21-activation-failure-site.md)。`src/error.rs` 定义现场、实例身份和清理失败，`src/lib.rs` 导出。`src/kernel/lifecycle.rs` 从实际执行分支记录 `Instantiate`、`Init` 或 `Publish`，将原始错误保留为 `cause`；回滚按原计划逆序逐项记录失败，不从历史推断实例身份。启动前校验保持原错误。README 说明新契约。

Linux：`scripts/cargo-safe test --locked --offline --test lifecycle --test assembly --test management --test behavior_policy`，78 项通过、0 失败。回归覆盖初始内存不足导致实例化失败、初始化 trap，以及相同业务错误在左右实例间互换时仍报告正确名称和独立清理错误（无 Profiler、零历史）。未单独注入批次发布失败，未跑全仓及跨平台测试。
