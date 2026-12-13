# Astra Final 编译与预链接实施记录

## 范围与基线

按 [实施索引](ostler-astra/ostler-astra-implementation-index.md) §4 联合场景 1、2、13、17 记录已经验证的部分。基线为 `3b099be40efc9302ad9c15af6d28e2a5e0b413b8`，原 Cargo.lock 的 SHA-256 为 `f3db6f42bd8346ba693572c464ace6bc05ea11f700fd021159e0d2407309bd4b`。使用 rustc 1.100.0、wasm32-unknown-unknown、Wasmtime 50.0.1、wit-bindgen 0.63.0、wit-component 和 wasmparser 0.263.0。此次锁文件变更未升级已有依赖。

Sol 负责静态契约，Astra 分别负责 Guest SDK、组件构建和 Engine。测试编写与复验由独立上下文中的 Astra 负责。另有独立 Astra 只读审查和复核。

## 实际路径

- 接口 crate 以 `#[capability]` 声明完整版本、方法和 codec。Provider 与 Consumer 通过 `export_plugin!` 生成分派、受限客户端及 core 的唯一 `ostler.contract.build`。两侧绑定均从 [固定 WIT](../wit/astra/plugin.wit) 生成。
- `ostler_build::componentize` 验证标记，构建组件，写入唯一顶层 `ostler.contract` 并重新读取。共享的 [容器解析器](../crates/contract/src/binary.rs) 跳过嵌套容器，不把子模块的声明当作外层身份。
- `Engine::inspect` 返回只读描述、原始长度和完整二进制摘要。宿主负责来源信任、内容审批及调用编译的线程选择。静态检查不能证明 ABI 有效。
- [Engine::compile](../crates/ostler/src/engine/mod.rs) 在昂贵工作前同时预留并发槽、对象数和原始字节权重。编译结束归还并发槽。共享 Component 持有 PluginPre 和实际许可，最后一个引用先释放可执行资源，再归还对象与字节额度。ComponentInfo 不延长许可寿命。额度不代表 RSS。
- [双 Store 测试](../crates/ostler/src/engine/tests.rs) 直接用同一 PluginPre 实例化两个真实 Store，执行写入、跨版本读取和停止，比较各自的状态与 Fuel。此路径没有 Driver，不能用作两个 Runtime 完成验收的证据。

## 审查及反例

| 条款 | 触发条件和影响 | 处置与证据 |
| --- | --- | --- |
| E-A03、EA-T19 | 宿主依赖合并 Wasmtime 功能可能开启 Guest 线程或异步 | [Engine 构造](../crates/ostler/src/engine/mod.rs) 显式关闭相关特性。复核了锁定引擎的配置顺序。在相同合法 ABI 下，未使用的普通内存模块可通过，共享内存模块被拒绝 |
| KA-T40 至 43 | 将 capability-id 的两个 string 字段交换顺序，原预链接路径仍然成功 | [ABI 校验](../crates/ostler/src/engine/abi.rs) 检查命名类型、字段顺序、参数名、方法签名、结果和九个错误分支。[负向测试](../crates/ostler/tests/astra_engine.rs) 修改前失败，修改后拒绝变体且仍能编译合法组件 |
| SD-T60 | SDK 的绑定查询和同名 Rust 业务方法冲突 | [宏](../crates/ostler-sdk-macros/src/capability.rs) 对普通和原始标识符统一诊断，业务方法可换 Rust 名并用 `#[wire("is_bound")]` 保留协议名。独立用例确认 `r#is_bound` 加 wire 覆盖也触发保留名诊断 |

## 验收证据

具体编号按测试函数上方的注释映射。相同编号涉及后续运行时行为时，此处只覆盖静态或技术层条件。

- [领域值](../crates/contract/tests/domain.rs)和 [schema](../crates/contract/tests/schema.rs) 检验严格编码、身份、重复项、限额及逐别名授权。隔离副本给只读导入额外放行 write 后，KA-T11 至 13 的 `!ro.allows("write")` 断言失败。
- [Engine 集成](../crates/ostler/tests/astra_engine.rs) 覆盖唯一权威声明、摘要、错误 ABI、同内容独立编译、最后一个许可的并发竞争以及失败后的释放。
- [SDK 集成](../crates/ostler/tests/astra_sdk.rs) 编译真实的独立 Guest 工作区。正例先编译成功，再把写调用改到只读客户端，要求 Rust 在目标调用处给出 E0599。此检查没有替代运行时动态越权拒绝。

## 实际运行

测试侧执行了以下命令。

```sh
scripts/cargo-safe test --locked -p ostler-contract --all-features
scripts/cargo-safe test --locked -p ostler --lib --test astra_engine --test astra_sdk --message-format short -- --nocapture
```

契约测试 10 项通过。第二条命令独立复验通过 29 项库测试（含原有 27 项）、7 项 Engine 集成和 3 项 SDK 集成。真实 Guest 使用 release 构建。Provider 从 123315 字节 core 生成 125049 字节组件，Consumer 从 124003 字节生成 125972 字节组件。两者均在 4 MiB 默认限制以内。

[技术边界测试](../crates/ostler/src/engine/tests.rs) 覆盖 CA-T27、SD-T28/29 中的应用错误、真实 UnreachableCodeReached Trap，以及 Stop 成功或业务失败后不可再次调用或初始化。独立临时副本中的两个变异均编译成功，再由目标断言检出。EA-T26/27 中故意不归还对象计数导致下一次合法编译返回 ObjectLimit。SD-T28 中把 Stop 后状态改成 Fresh 导致重复初始化成功。恢复后两项均通过。

## 工作区门禁

以下命令均通过。三个 policy-fixtures 工作区的锁文件只补齐新增的本地契约依赖。全量测试共 301 项通过，0 项失败，跳过 1 项原有的手动 profiler 计时实验，已包含上述专项测试。全量测试耗时约 24 分 39 秒，systemd 记录的构建与测试进程组内存峰值为 3 GiB，交换空间峰值为 52.7 MiB。这些数字不能推算单个组件的运行开销。对本次涉及的 Rust 文件单独执行了 rustfmt 检查。

```sh
scripts/cargo-safe check --workspace --all-features --locked
scripts/cargo-safe clippy --workspace --all-targets --all-features --locked --message-format short -- -D warnings
scripts/cargo-safe test --workspace --all-features --locked --quiet
scripts/cargo-safe check --locked -p ostler-sdk --no-default-features --target wasm32-unknown-unknown --target-dir target/astra-guest --release
```

## 未完成项

现有 kernel-sdk、Kernel、CLI 及原来的测试和示例仍消费 0.1.0。新 Engine 只接收 0.2.0，不做自动转换或版本回退。后续迁移必须移除旧入口。尚未验证新运行域的请求接纳、真实父子调度、Consumer 调用 Provider、宿主类型化客户端、跨 Runtime 共享、受损 Backend 处置及 Driver 强制退出。当前样本不能用于确定生产容量默认值。
