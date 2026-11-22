# B01 显式绑定诊断完成报告

[实施约定](../discussions/2026-11-21-explicit-binding-errors.md)。`src/assembly/mod.rs` 在验证显式覆盖时返回 `AssemblyError::UndeclaredBinding` 或 `IncompatibleBinding`，保留消费者、别名、指定目标；只有后者携带所需能力 ID 和精确版本。成功检查借用现有 ID 与版本，不为诊断复制能力声明。README 已更新宿主匹配方式。未动低层错误、配置转换或候选选择逻辑。

Linux：通过 `scripts/cargo-safe test --offline --locked` 运行 `tests/assembly.rs` 的显式目标、未声明别名、可选绑定三个相关用例及 `tests/management.rs` 的允许列表用例，4 通过、0 失败。覆盖同别名双消费者中仅第二条绑定错误、能力缺失、版本不匹配、未选候选的别名错误、无回退和配置目标未授权。未跑全仓或跨平台测试。
