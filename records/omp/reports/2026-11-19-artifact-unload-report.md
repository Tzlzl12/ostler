# 显式卸载编译制品：完成报告

方案与修复前复现：[讨论记录](../discussions/2026-11-19-artifact-unload.md)。

- `Kernel::unload_artifact` 按精确 `ArtifactId` 同步删除制品与包登记，归还名额。仍有非结束实例时返回 `Error::ArtifactInUse` 和实例 ID；未知、外部和已卸载 ID 返回 `UnknownArtifact`。不更改磁盘包、集合索引和已结束实例历史。
- 生命周期让实例记录制品 ID，规划阶段借用声明，额外编译句柄只活到实例化结束。排队激活执行时重新校验 ID，不能借卸载后重新加载的同名制品继续执行。集合 `PackageRef` 可按原摘要及现时授权重新读取并生成新 ID。
- 回归覆盖初始化让出和故障结束、停止排空期间、共享制品仍在用、裸字节同名登记保护、排队的整批失效及集合快照重新加载。[独立 example](../../../examples/artifact_unload.rs) 用固定包演示单个名额的恢复；不改 CLI、不编译 guest。

## 验证

- Linux：`scripts/cargo-safe test --offline --locked --lib kernel::tests` 8 项通过；`scripts/cargo-safe test --offline --locked --test lifecycle --test collections` 21 项通过。
- `scripts/cargo-safe run --offline --locked --example artifact_unload`：运行中卸载被拒绝；uppercase 停止后 greeter 仍不能注册；卸载 uppercase 后，同一 Kernel 注册 greeter 成功。只注册 greeter，不启动它。
- 新示例通过 `rustfmt --check`，工具报告了仓库配置既有的 nightly-only 与旧选项警告。未运行全仓或跨平台测试。

边界：不自动停机或淘汰，不热替换，不保证进程 RSS 立即下降。新增公开 `Error::ArtifactInUse`，穷举匹配 `Error` 的宿主需纳入该变体。
