# 运行时配置中的集合索引路径

在 Unix 上，配置 `collections = ["/"]` 和 `roots = ["welcome"]` 会走到 [`Kernel::configure` 的索引目录授权](../crates/ostler/src/config/application.rs#L48)。根路径没有父目录，原先的 `expect` 会触发 panic。

建议裁判在非空 roots 的配置中指定文件系统根路径，断言库返回包含该路径的 `ManagementError::InvalidConfig`，CLI 的 `call` 以退出码 1 结束且 stdout 为空。空 roots 仍应返回空启动回执。普通索引路径继续先检查目录授权，再读取文件。[空 roots 验收](../crates/ostler/tests/behavior_policy.rs#L995)与[目录授权验收](../crates/ostler/tests/behavior_policy.rs#L1251)覆盖这两个既有边界。
