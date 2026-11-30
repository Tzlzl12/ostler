# 宿主授权与编译期策略宏

[`BehaviorPolicy`](../crates/ostler/src/policy.rs) 由宿主构造，`Kernel` 在执行请求时检查授权。读取策略 TOML 和生成 Rust 构造调用属于编译期适配，由默认启用的 [`compiled-policy` 功能](../crates/ostler/Cargo.toml) 提供。

## 验收边界

- 使用独立消费项目，设置 `default-features = false`，通过 Rust 构造授权并创建 Kernel。该项目的常规及构建依赖树应排除 `kernel-policy-macros`。在同一依赖上单独启用 `compiled-policy` 后，消费项目可以用 `behavior_policy!` 创建 Kernel。
- 保留[现有宏验收](../crates/ostler/tests/compiled_policy.rs)对重导出、依赖改名和策略文件触发重编译的覆盖。关闭宏时，运行时授权验收仍可执行。
- [按实例授权](../crates/ostler/src/kernel/mod.rs#L139)先验证目标属于本 Kernel 且正在运行。允许复用全部实例时可直接完成；逐实例授权时只检查已有授权 ID，清理已失效项后再加入目标。同名实例重启后的代际身份继续由[授权验收](../crates/ostler/tests/behavior_policy.rs#L532)覆盖。
