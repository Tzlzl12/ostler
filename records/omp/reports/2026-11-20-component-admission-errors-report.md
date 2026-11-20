# 组件准入错误分类：完成报告

[讨论与决策](../discussions/2026-11-20-component-admission-errors.md)。`src/error.rs` 删除 `Abi`；`src/kernel/artifact.rs` 在编译失败时返回 `ComponentCompile`；`src/component.rs` 将接口匹配失败映射到 `ComponentAbiMismatch`，将宿主注册 linker 失败归入 `Runtime`。`src/observation.rs` 同步 tracing 的 `error_kind`；README 说明迁移。包报表未新增字段。

Linux 上执行 `scripts/cargo-safe test --locked --offline --test management --test lifecycle --test behavior_policy`，48 项通过，0 失败。直接安装与同一批次的两类坏包均不依赖 Profiler 或英文报错；批次保留成功登记项及各失败目录。未注入宿主 linker 注册故障，未跑跨平台或全仓测试。
