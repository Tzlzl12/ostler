# 装配计划返回绑定原因

[讨论记录](../discussions/2026-11-20-binding-reason.md)。`src/assembly/mod.rs` 在选择分支生成 `ResolvedBinding { target, reason }`。`AssemblyPlan::starts` 返回 `PlannedInstance`，请求侧仍只提交目标或答案。`src/lib.rs` 导出结果类型；计划和生命周期共用 `graph.rs` 校验目标，激活不使用原因。两个 README 已说明迁移和示例入口。

Linux 实跑 `scripts/cargo-safe run --offline --locked --example assembly_choices`，输出全部三种原因；同一 formatter 可以在同一计划中同时是一个消费者的显式绑定和另一个消费者的唯一候选。`scripts/cargo-safe test --offline --locked --test assembly --test collections`：28 + 10 项通过，涵盖显式覆盖相反答案、权限过滤后只剩一个候选、旧选择重用、可选依赖缺席及实际激活。未跑全仓或跨平台测试。
