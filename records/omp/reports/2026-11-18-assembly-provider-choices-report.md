# 批量装配歧义与记住选择：完成报告

方案：[讨论记录](../discussions/2026-11-18-assembly-provider-choices.md)。

- `src/assembly/mod.rs` 继续拥有唯一装配流程；唯一可用项自动绑定，报表不会列出未授权启动的候选。`AssemblyError::AmbiguousProviders` 替代单项 `AmbiguousProvider`，返回本轮已遍历依赖中的结构化选项。显式绑定优先，缺失与权限错误仍独立，未选分支不展开。
- `src/assembly/choice.rs` 按声明内容、依赖、消费者及排序后的精确候选身份绑定选择；发行包含版本及组件摘要，本地 ID 仅限当前 Kernel。宿主将 `ProviderChoice` 交给 `AssemblyRequest::with_provider_choices`；稳定选择支持持久化往返，不规定文件格式。匹配不授予权限、不跳过最终图校验。
- 两个现有公开错误匹配点迁移到批量结构。集合及装配用例覆盖本地目标、跨 Kernel 恢复、显式覆盖、候选内容和权限变化、保留本轮已选项及选择形成循环。
- [`examples/assembly_choices.rs`](../../../examples/assembly_choices.rs) 内嵌运行配置，读取固定集合索引，仅规划。无新 guest、无磁盘缓存、无 CLI 或 TOML 解析 API 改动。

## 验证

- 经 `scripts/cargo-safe` 在 Linux 执行：`assembly` 28 通过，`behavior_policy` 16 通过。`collections` 首轮 8 通过；新增用例的测试消费者还声明了 echo，修正夹具去掉该能力后，单独重跑该用例通过。`management` 迁移的 `duplicate_identity_is_rejected_and_versions_do_not_select_latest` 通过。
- 实跑 `scripts/cargo-safe run --offline --locked --example assembly_choices`：首次返回两条；按不同答案得到计划；相同请求零提问；只改消费者名时只问 `welcome-c`；共用候选多一个时，两处均重新提问。
- 两个新增 Rust 文件通过 `rustfmt --check`；全局格式化配置有既有 nightly-only/旧选项警告。未运行全仓或跨平台测试。
