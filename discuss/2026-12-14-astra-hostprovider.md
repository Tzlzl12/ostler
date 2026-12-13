# Astra Final 原生服务接入

基线 `cfad7dcf`。依据 [实施索引](ostler-astra/ostler-astra-implementation-index.md) 联合场景 5、7、9 和 [HostProvider](ostler-astra/ostler-astra-07-hostprovider.md)。使用 rustc 1.100.0、Wasmtime 50.0.1 和 wasm32-unknown-unknown，沿用现有锁定依赖。Astra 主控负责接纳、执行和生命周期集成，native_adapter 负责回调适配器。native_tests 和 native_verify 独立编写测试与验收。native_review、native_recheck、native_final 和 native_disposal_review 负责只读审查与复核。

## 实际接口与边界

宿主实现 `ostler::runtime::HostProvider`，通过 `runtime.provide(ProviderSpec::new(descriptor, service)).await` 提供服务。原生服务必须是无 Import 的可信叶节点，不能持有本域控制端或间接等待本域。外部任务的资源安全由宿主保障。

- [接纳与结果](../crates/ostler/src/runtime/provide.rs) 使用管理队列。已知拒绝交回原对象，移交后失去结论返回 OutcomeUnknown。拒绝回复未取走时仍由运行域保护对象的析构。
- [Driver](../crates/ostler/src/runtime/driver/execution.rs) 根据真实调用方生成 Caller，复用 Wasm 的固定授权、FIFO、期限、实例占用与清理顺序。原生实例没有 Component、Init 或反向桥接入口。
- [回调适配器](../crates/ostler/src/runtime/native.rs) 在每个同步片段建立同域标记。分别处理构造、轮询、Future 析构与对象析构。主故障与两次析构失败各保留有限诊断。panic payload 析构再次 panic 时，先通知 Driver 发生致命错误，再处置第二个 payload。若最后一次处置也 panic，则遗忘最后一个 payload，限制递归析构。无法保证 panic=abort 或进程终止后的收尾。

## 验证映射

| 测试 | 对应规范及实际场景 |
| --- | --- |
| [ownership.rs](../crates/ostler/tests/astra_native/ownership.rs) | HA-T01–06、08–17、35、47、51、55 涉及的身份、静态准入、取消、对象返还与失联 |
| [guest.rs](../crates/ostler/tests/astra_native/guest.rs) | HA-T07、18–20、26、38、45–46、54、56 涉及的真实 SDK 组件、授权、嵌套直接调用者、回滚与闭合停止 |
| [work.rs](../crates/ostler/tests/astra_native/work.rs) | HA-T10、21、23–27、48–49、52–53 涉及的外部任务、排空、期限、强退和业务错误 |
| [callback.rs](../crates/ostler/tests/astra_native/callback.rs) | HA-T28–34、37–43、47–48 涉及的重入观察、回调和析构故障、期限溢出与同轮致命错误 |

测试侧在隔离源码副本中运行 `scripts/cargo-safe test --manifest-path <副本>/Cargo.toml --target-dir target -p ostler --test astra_native --all-features --locked <过滤器>`。先确认正常实现通过，再分别禁用 import.allows、遗忘 Provider、把 Draining 改为 Running。sdk_authority 用例检出只读别名越权，cancellation_and_drain 用例分别检出缺失析构和错误状态。三个变异均编译成功并按预期导致断言失败，未写入交付源码。

## 审查反例

无人领取的拒绝回复在对象和 panic payload 析构连续失败时可能漏报致命错误。改为经弱引用通知所属运行域，与正常关闭共用传输锁裁定终态。测试侧在修正前复现已唤醒业务仍获下一次 poll 的问题。Driver 在处理可能释放对象的命令后、WorkSet 内每个工作轮询前及提交正常报告前检查处置结果。

清理期限溢出时用独占工作完成处置并保留占位，不调用没有合法期限的 Stop。命令构造与载荷压缩在传输锁外完成，传输队列按接纳上限预留。跨线程间接等待、外部服务实际拥有的资源、完整事件流与旧 Kernel 调用方迁移未由本次测试证明。

## 最终复验

独立复核确认，致命错误的登记早于第二个 panic payload 的析构。回归测试 `unclaimed_rejection_is_fatal_before_second_payload_drop_finishes` 通过跨线程握手暂停后一次析构，此时 Driver 已失败，shutdown 观察者收到 DriverGone。若终态在异常登记前已经发布，后来的析构不会追溯修改结果。

```sh
CARGO_INCREMENTAL=0 scripts/cargo-safe test --locked -p ostler --all-features --lib --test astra_engine --test astra_sdk --test astra_runtime --test astra_native
scripts/cargo-safe check --workspace --all-features --locked --message-format short
scripts/cargo-safe clippy --workspace --all-targets --all-features --locked --message-format short -- -D warnings
```

联合复验 93 项通过，包含库 49 项、Engine 7 项、SDK 3 项、Runtime 17 项与 Native 17 项。为排除变异副本共用 target 目录产生的旧构建影响，最终联合测试禁用了增量编译。全工作区检查、全目标 Clippy 和本次 Rust 文件的 rustfmt 检查通过。未运行全工作区测试。本记录中的编号标示用例涉及的规范条款，不代表全部 HA 子场景已验证。
