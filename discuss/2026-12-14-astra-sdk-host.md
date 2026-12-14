# Astra Final SDK 宿主客户端与 Native 分派

基线 `ffbab76c`。依据 [实施索引](ostler-astra/ostler-astra-implementation-index.md) 联合 1、3、9、13、17 和 [SDK](ostler-astra/ostler-astra-12-sdk.md) 第 3、4、7 节。锁定 rustc 1.100.0、Wasmtime 50.0.1、wit-bindgen 0.63.0、构建工具直接依赖 wit-component 0.263.0。主控 Astra 实现，sdk_host_tests 与 sdk_native_tests 分别独立负责真实组件与原生测试，sdk_host_review、sdk_final_review、sdk_relative_review 只读审查。

## 宿主用法

在宿主依赖图启用 ostler-sdk 的 `host` 特性，接口包沿用原有 capability 声明。以共享接口 api::Store 为例，宿主可直接使用生成的客户端。

```rust
let store = api::StoreApi::client(&instance)?;
let value = store.read("current".into()).await?;
```

[客户端](../crates/ostler-sdk/src/host.rs) 只克隆非控制 Instance 和精确能力身份。构造时核对不可变导出契约，实际调用仍经过 Instance::call。历史客户端不能保活运行域或编译额度。请求使用接口声明的 codec 和有序参数元组。编码失败没有调用，NotStarted 能确认目标业务没有进入，但 Driver 可能已经收到请求。其他内核错误原样保留，OutcomeUnknown 不重试。成功回复和应用错误的解码失败保留原始字节，应用错误区分 Guest 与 Native，默认格式化不泄漏业务值。

Native 宿主用 StoreApi::export() 构造声明，在 HostProvider::call 内调用 StoreApi::dispatch_native(self, &request)。先核对完整能力身份，再复用业务分派。外层错误表示能力、方法或 codec 不匹配，宿主自行决定如何对外表达。内层结果区分成功字节和应用错误字节。未引入新的权限表、调度队列或 WIT。

## 审查与回归

[过程宏](../crates/ostler-sdk-macros/src/capability.rs) 在 SDK 自身判断宿主特性，避免要求接口 crate 声明同名特性。审查发现同级客户端类型及构造方法可能与用户名称冲突。改为在既有 StoreApi 模块下生成 client 函数和 HostClient 类型。业务方法单独解析，保留业务名 new、try_from、Client 和 HostClient。生成副本按模块层级修正 self 与 super 相对路径，原 trait 不改写。修正了 NotStarted 的移交语义说明。

| 验收 | 证据 |
| --- | --- |
| SD-T04–07、10、14、20–22、24–25、29、33、56–57、59–61 | [真实宿主和 Guest](../crates/ostler-sdk/tests/host_guest/host_guest.rs) 共享同一接口 crate，在真实 Clock 与 Engine::run 下交错 typed 和动态调用，核对同名版本、授权、协议错误与 Trap，并由手动 Driver 验证两运行域和最后许可释放 |
| SD-T04、18–21、23、31–33 | [Native](../crates/ostler-sdk/tests/host_native.rs) 使用独立二进制 codec，核对原始字节、错误来源、编码和解码、重入、Driver 失联、取消后占用、客户端生命周期与名称解析 |
| SD-T05、12–14、34、36、60 | [原有跨 crate 验收](../crates/ostler/tests/astra_sdk.rs) 实际编译 Provider 和 Consumer，检查唯一声明和受限方法的编译诊断 |

复核还发现限定关联类型的分隔位置会随路径变化而移动。宏现按实际增加的路径段数同步修正 QSelf.position。回归使用 `<HostClient as self::Wire>::Reply`，嵌套模块另覆盖 super::Binary、self::Client 与 super::HostClient。

## 验证

- `scripts/cargo-safe test -p ostler-sdk --no-default-features --features host --locked --test host_native` 在工作区与隔离副本各通过 7 项，不启用 JSON。原先在 /tmp 准备隔离缓存触及 tmpfs 容量，已清理并改在仓库 target 下使用独立副本。
- 隔离副本分别用同一命令选取单个用例并传入 `-- --exact`。SD-T04/31 忽略版本导致缺少 MissingCapability，SD-T21/31 误把 Native 来源改成 Guest，SD-T23/32 把 OutcomeUnknown 降级为 NotStarted，SD-T33 最后控制端析构时不再发出关闭信号。四项均编译成功并在对应断言失败，未修改交付源码。
- `scripts/cargo-safe test --locked --all-features -p astra-host-guest-tests -p ostler-sdk -p ostler --test host_guest --test host_native --test astra_sdk --test astra_runtime --test astra_native --test astra_materialize --test astra_observation` 在最新相对路径及关联类型修正后独立复验。7 组分别为 3、7、3、17、17、10、13 项，共 70 项通过。实际重编 wasm32-unknown-unknown release Guest，完成组件化和真实调用。服务约 144 秒，峰值 1.4 GiB。
- SD-T02/58 使用 `scripts/cargo-safe tree -p ostler-sdk --locked --target wasm32-unknown-unknown --all-features --edges normal,no-proc-macro`，普通直接依赖仅 serde、serde_json、wit-bindgen。即使选中 host，Guest 目标也不依赖 ostler、Wasmtime、文件构建器或 executor。`scripts/cargo-safe check --locked -p ostler-sdk --no-default-features --features host --target wasm32-unknown-unknown --target-dir target/astra-guest --release --message-format short` 通过。
- `scripts/cargo-safe check --workspace --all-features --locked --message-format short`、`scripts/cargo-safe clippy --workspace --all-targets --all-features --locked --message-format short -- -D warnings` 和变更 Rust 文件的 rustfmt 检查通过。未运行全工作区测试。

本轮未实现外围来源读取与发布，也未移除旧 Kernel、Package、Policy 或 CLI 旧调用方。SD-T03、44–55 等需随对应模块继续核查。未更改业务描述协议、Runtime 资源限额或默认 Guest feature。
