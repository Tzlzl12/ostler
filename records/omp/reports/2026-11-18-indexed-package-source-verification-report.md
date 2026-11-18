# 集合加载来源验证修复报告

方案与真实插件复现：[讨论记录](../discussions/2026-11-18-indexed-package-source-verification.md)。

- [`src/package/registry.rs`](../../../src/package/registry.rs)：目录通过授权后，只有已验证的同一来源可跳过读取。新来源必须读取受大小限制的 `plugin.wasm` 并匹配索引摘要，成功后才登记。已有制品身份、清单和摘要一致时复用其编译结果；首次制品及显式登记转为已验证时仍检查内嵌清单。
- [`tests/collections.rs`](../../../tests/collections.rs)：扩展既有跨目录复用测试；第二个目录损坏时返回 `DigestMismatch`、不登记、不启动；恢复文件后启动并实际调用 guest，`ArtifactId` 不变；该来源验证后移除文件仍可使用内存快照。
- 根 README 和 [`interaction` 示例说明](../../../examples/README.md#分阶段链路配置集合装配执行) 区分首次读取和已验证快照。不新增公开 API、依赖、示例或平台适配，不改固定交付包。

验证：`scripts/cargo-safe test --offline --locked --test collections`，Linux 上 8 通过、0 失败。未运行跨平台或全仓测试。

边界：不验证已登记来源此刻的磁盘状态，不做目录监听、自动重载或热更新。
