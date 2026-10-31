# 运行时能力装配完成报告

日期：2026-10-31。[讨论与契约](../discussions/2026-10-31-runtime-assembly.md)。

## 实现与范围

- 新增 `src/assembly.rs`：宿主给出启用根、允许启动/复用的候选，库依据 provides/requires 和精确版本展开依赖，生成可检查计划，不再要求应用手写每条绑定。
- 显式覆盖严格优先且不回退；无覆盖仅选择唯一合格提供者。缺失、歧义和未授权目标均有结构化错误，歧义列出候选名称及目标。未覆盖的 optional 不自动绑定。
- 新增 `Kernel::artifact_manifest` / `instance_manifest` 纯查询。清单与运行状态仍由 Kernel 唯一持有，没有第二份持久服务注册表。
- 生命周期拆出共用纯预检，装配和实际 activate 复用名称、额度、契约及环检查；实际执行继续复用批次初始化、发布、失败回滚和显式停止。未变更 WIT、SDK、取消或调度协议。
- 正式 `examples/interaction.rs` 改为清单驱动装配，按计划生成名称映射与逆初始化清理顺序，不再手写 bind；README 和 examples/README.md 同步说明。
- 主代理编写全部产品/示例/文档；测试代理编写 `tests/assembly.rs` 及 fixture 的 stamp/init-record 特性，主代理逐项复核并独立复跑。

其他涉及文件：`src/kernel.rs`、`src/kernel/lifecycle.rs`、`src/lib.rs`、`src/manifest.rs`、`tests/fixture/Cargo.toml`、`tests/fixture/src/lib.rs`。本轮没有新增依赖，Cargo.toml/Cargo.lock 的已有用户修改经前后 SHA-256 核对保持不变。

## 重点接口复核

本表仅覆盖本轮新增接口及受影响启动边界，不是完整安全审计。

| 接口 | 所有权、结果及约束 | 复核 |
| --- | --- | --- |
| `AssemblyRequest::new`、`allow_start`、`allow_existing` | 请求自持根/候选/授权；builder 不执行 guest。根需非空、唯一、在新候选中；Existing ID 按集合去重且规划时需 Running | 保留；身份、覆盖声明对全部授权输入校验 |
| `Kernel::assemble` | 纯查询；只展开选中图，只在本次范围选择；无实例分配或 guest 初始化 | 源码确认无 State.next；init-fail 制品规划成功后实际启动才失败 |
| `AssemblyPlan::roots`、`starts` | 根按请求顺序；新增实例按入选候选插入顺序，不与拓扑序混同 | 多根、共享提供者及返回 ID 映射实测 |
| `AssemblyPlan::reused`、`initialization_order` | 只列实际使用的 Existing ID；新实例依赖先行序可用于本批逆序停止 | 不包含仅授权未使用 ID；不接管共享旧实例清理 |
| `AssemblyPlan::into_specs`、原 `Kernel::activate` | 消费计划交给原执行器；执行时复核状态，不重新选择候选；返回 ID 与 starts 同序 | 停止提供者、占名、额度变化三类过期计划拒绝 |
| `artifact_manifest`、`instance_manifest` | 返回拥有的清单副本，未知/外核 ID 拒绝；Ended 仅在历史保留期可查 | 修改副本不改权威清单；查到不代表可用 |
| `AssemblyError`、`ProviderCandidate` | 区分 EmptyRoots、DuplicateRoot、RootNotAllowed、TargetNotAllowed、MissingProvider、AmbiguousProvider 和透明 Kernel 错误；候选不是重复输入源 | 能力字段 Box 化避免大错误枚举，保留结构化上下文 |

跨接口不变量：未入选候选不启动；自动排除自提供者，显式自绑定为环；旧实例及已冻结计划不会因新候选出现而改绑。执行依赖的提供者 ID 是原代际，失效不跟随同名替身。计划不是资源预约或全局可撤销授权凭证，可信宿主仍可直接使用低层显式 activate。

## 主代理最终验证

全部命令退出状态均为 0，日志前缀为 `/tmp/kernel-assembly-final-`：

| 验证 | 结果 |
| --- | --- |
| `cargo test --workspace --locked -j2` | 5 单元测试、66 集成测试（新增装配 25 项）、1 SDK doctest 全部通过，无失败或忽略 |
| `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings` | 通过 |
| 根及独立 guest workspace 的 `cargo fmt --all --check` | 通过；已有环境 formatter 配置的 nightly/弃用警告仍存在 |
| `RUSTDOCFLAGS=-Dwarnings cargo doc --workspace --no-deps --locked -j2` | 通过 |
| `cargo +1.97.1 check --workspace --all-targets --locked -j2 --target-dir target/msrv-check` | 项目 MSRV 通过，包含环境中用户已有的升级依赖 |
| 独立 guest 构建、两份 `componentize`、正式 `interaction` / `minimal` | 按 examples/README 命令重新构建/编码成功；stdout 分别为 `Hello, ADA!` / `HELLO` |

实际互调证据：唯一提供者的 log/count 变化而消费者本地日志为空；中继 stamp 和叶子日志分别留痕证明多跳；两个根写入同一共享实例；Existing 自动选择保留旧状态，后装新提供者不抢走调用；init-record 在初始化期间成功访问批内提供者。回滚日志严格为旧内容后追加 A、B，旧提供者仍可使用。未把 echo 回显或只检查结果字符串当作互调证明。

## 边界与未覆盖

- allowlist 是宿主的选择授权，不证明插件语义、来源可信或 OS 权限安全。同步编译、软 deadline 等原型边界未变化。
- 不是全局约束求解器；多个匹配候选仍报告歧义，不尝试回溯挑选能组成某个可行图的实现。安装、目录发现、自动下载、版本范围、热改绑和配置持久化不在本轮。
- 计划期间不运行 guest；执行仍可能因并发工作、Busy、资源或业务初始化失败而回滚，不能保证“规划成功即启用成功”。
- 未跑 Windows/macOS、CPU 基准、并发压力或全部特性组合；三跳初始化顺序、Initializing/Ready 的 Existing 候选、所有 optional/Existing 组合未逐一穷举。两节点初始化依赖和多跳调用已有真实组件证据，不扩张其结论。
- 用户提出的更广泛嵌入配置选项明确留待下一轮；方法 enum/类型化客户端也未混入此次实现。

## 版本管理

本轮独立 change：`vznkusok`；完成描述及 commit ID 以最终 jj 日志/交付消息为准。父 change `lypuzxmw` / `911535e7` 的用户依赖修改原样保留且没有代为整理描述，本轮差异不包含 Cargo.toml/Cargo.lock。验证后创建独立本地完成提交并另开工作 change，未推送。
