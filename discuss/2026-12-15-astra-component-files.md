# Astra 单文件组件读取与发布

基线 `d66d5b69`，rustc 1.100.0，Wasmtime 50.0.1，wit-component 0.263.0，tempfile 3.27.0，rustix 1.1.6。依据 [实施索引](ostler-astra/ostler-astra-implementation-index.md) 联合 12、13，[SDK §9](ostler-astra/ostler-astra-12-sdk.md) 与 [Assembly §8](ostler-astra/ostler-astra-11-assembly.md)。Terra 实现读取，Sol 实现发布，主控 Astra 负责接口整合、缓冲增长、平台修正和使用示例。另两个独立 Sol 上下文负责测试编写及最终验收。files_review 和 files_recheck 独立只读审查。

## 资源和信任边界

启用 ostler-build 的 `files` 特性即可使用 [ostler_build::files](../crates/build/src/lib.rs)。纯字节构建默认不启用文件工具。未改变 WIT、Engine 或 Runtime 接口，未增加注册表、调度器或 CLI 业务协议。

- [SourceReader](../crates/build/src/read.rs) 由宿主持有，发现和选中重读共享同一计数器。每次只处理一个打开的普通文件，回调借用内容，返回后释放缓冲。宿主自行复制的字节由宿主管理。读取量按实际成功读取的字节累计，包含失败前的部分和超限探测。余额耗尽时不能再检查 EOF，返回 BudgetExhausted。默认单份 4 MiB、探测 1 字节、累计 128 MiB。逻辑缓冲上限不能保证 RSS。
- [publish_component](../crates/build/src/publish.rs) 在可信、稳定的同一目录写完临时文件，关闭写端后以硬链接原子创建目标。只清理暂存名。已存在、不支持、未发布、已发布但清理失败、结果未知分别报告。不降级为覆盖写入，不承诺断电持久化或敌对文件系统隔离。
- 初审发现 Linux 的 EPERM 也可能表示文件系统不支持硬链接，Windows 的普通临时文件属性会随硬链接保留。现将 Linux EPERM 归为 Unsupported，包含当前策略禁用的情况，EACCES 保留为 NotPublished。Windows 用 File::create_new 配合临时名管理。独立复核未发现阻断，Windows 未实机验证。

## 验收映射

| 规范 | 证据 |
| --- | --- |
| SD-T44–47 | [公开读取测试](../crates/build/tests/files.rs) 和 [私有读取测试](../crates/build/src/read/tests.rs) 覆盖默认上限、零长度提示、读取途中增长、部分成功后的 I/O 错误和累计预算耗尽 |
| SD-T46–49、AS-T50 | [真实来源集成](../crates/ostler/tests/astra_sources.rs) 验证发现不截断、变更内容拒绝、核验后替换路径仍编译原切片、批次绑定、调用、停止和关闭 |
| SD-T50–52 | [发布测试](../crates/build/tests/publish.rs) 和 [异常路径](../crates/build/src/publish/tests.rs) 覆盖已有文件、悬空链接、并发竞争、不支持、提交确认丢失和提交后清理失败 |
| 联合 12、13 的外围步骤 | [运行说明](../crates/ostler/examples/README.md) 包含 SDK Guest 构建、发布与重读装配命令。示例停在内容与逐边审批前，实际执行由集成测试验证 |

## 实测

- 独立测试侧运行 `scripts/cargo-safe test --locked -p ostler-build --all-features`，6 项单元、5 项读取和 3 项发布集成通过。运行 `scripts/cargo-safe test --locked -p ostler --all-features --test astra_sources --test astra_assembly --test astra_materialize`，2 项来源、14 项规划、10 项物化通过。共 40 项，含真实 wasm32-unknown-unknown Guest 构建、组件化、预链接、绑定、调用、停止和关闭。
- 隔离副本先通过 14 项基准测试，再用 `scripts/cargo-safe test --offline --locked -p ostler-build --all-features` 配合各自用例过滤及 `-- --exact` 反向验证。SD-T46 把耗尽预算当 EOF，SD-T50 用覆盖式 rename 替换硬链接，SD-T52 把已发布后的清理失败误报为未发布。三处变异均编译成功，各由对应断言检出。隔离目录已清理。
- 逐项运行示例说明中的构建与运行命令。两个文件均发布成功，根的 ro 和 rw 均绑定到 source-1，opt 未绑定。示例不做业务调用。
- `scripts/cargo-safe check --workspace --all-features --locked --message-format short`、`scripts/cargo-safe clippy --workspace --all-targets --all-features --locked --message-format short -- -D warnings` 以及变更 Rust 文件的 rustfmt 检查通过。
- SD-T47 以连续两次读取 4 MiB 文件及缓冲所有权审计验证，未动态量测分配。SD-T51 通过注入 Unsupported 验证无回退，未在不支持硬链接的文件系统上实测。未运行全工作区测试。旧 Kernel 和 CLI 调用方、配置解析及宿主授权迁移不在本次改动中。
