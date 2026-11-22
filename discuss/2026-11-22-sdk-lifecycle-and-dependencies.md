# SDK 作者宏与内核契约对齐：可选依赖与生命周期钩子

日期：2026-11-22  
参与者：总指挥、Codex（Astra）  
范围：[`sdk/`](../sdk/)、[`sdk/macros/`](../sdk/macros/)、[`src/client_generation.rs`](../src/client_generation.rs)、[`tests/`](../tests/)（不改动 `wit/plugin.wit` 或 `src/kernel/` 既有运行时语义）。

---

## 一、背景与已排查的前置结论

[`PluginPackager::package`](../src/package/build.rs#L129) 从 core Wasm 提取内嵌清单，确认编码后的组件清单一致，再由它生成 `plugin.toml`。[`Kernel::prepare_package`](../src/package/registry.rs#L216) 校验最终组件和集合快照中的清单，差异会触发 `CollectionError::ManifestMismatch`。在由 `#[kernel_sdk::plugin]` 生成入口和清单的路径上，手改外部 TOML 无法补上宏缺失的依赖声明。低层 [`Plugin` / `register_plugin!`](../sdk/src/lib.rs#L26) 已支持自定义生命周期，自有构建流程可以提供对应的内嵌清单。

对照内核已实现的能力与 `sdk/macros/src/plugin.rs` 的展开逻辑，先明确排除一项，再聚焦两项真实缺口：

- **已排除：不推翻“provider 统一依赖权限”**  
  核对 [`records/pi/discussions/2026-11-07-rust-plugin-contracts.md:111`](../records/pi/discussions/2026-11-07-rust-plugin-contracts.md#L111)，所有导出方法共享 `#[provider]` 结构体声明的全部 `#[require]` 依赖，是当时为消除嵌套命令模块而明确选定的简化契约。本轮保持该约定，不在方法上增加依赖收窄属性。

---

## 二、议题一：打通 `#[kernel_sdk::plugin]` 的可选依赖（`#[require] dep: Option<Client>`）

### 1. 现状与断层
- **内核侧已完备**：
  - [`wit/plugin.wit:20`](../wit/plugin.wit#L20)：`resolve(alias) -> result<option<own<capability>>, call-error>`。[激活规划](../src/kernel/lifecycle.rs#L386) 为已声明但未绑定的可选别名保留值为 `None` 的条目。[`Shared::resolve`](../src/kernel/calls.rs#L215) 对该条目返回 `Ok(None)`，未声明或越权时返回 `Err(Error::NotBound)`。[`Host::resolve`](../src/component.rs#L173) 在 `None` 分支直接返回，不分配句柄。
  - [`src/manifest/mod.rs:46`](../src/manifest/mod.rs#L46) 与 [`src/assembly/mod.rs:374`](../src/assembly/mod.rs#L374)：支持 `optional = true`，装配时未显式绑定的可选依赖保持缺席，不报 `MissingProvider` 也不自动拉起其他候选。
- **SDK 侧缺失**：
  - [`sdk/src/__private.rs:15-24`](../sdk/src/__private.rs#L15-L24) 的 `Contract` / `ContractClient` 仅在具体客户端类型（如 `UppercaseClient` 或 `generate_guest_client` 生成的 `CounterClient`）上实现；
  - [`sdk/macros/src/plugin.rs:328-338`](../sdk/macros/src/plugin.rs#L328-L338) 生成 `[dependencies.<alias>]` 时只拼接 `ID_TOML` 与 `VERSION_TOML`，从不输出 `optional = true`。
  - 结果：插件作者无法在 `#[provider]` 中编写 `#[require] cache: Option<CacheClient>`，正规打包的 SDK 插件完全用不了内核的可选依赖机制。

### 2. 建议方案（Codex 同意用字段类型表达可选性）
为遵守“通过 Rust 类型系统解析跨 crate 类型与类型别名，不靠语法路径猜测”（[`README.md:556`](../README.md#L556)），建议不在过程宏里匹配 `Type::Path` 是否叫 `Option`，而在 [`sdk/src/__private.rs`](../sdk/src/__private.rs) 中分层：

1. **具体客户端继续实现 `Contract` / `ContractClient`**。在 `__private` 新增一个仅用于 `#[require]` 字段的 `Dependency` trait，生成器的清单与初始化都从它读取字段契约：
   - 对所有 `T: ContractClient` 实现 `Dependency`：
     - `const ID_TOML: &'static str = T::ID_TOML;`
     - `const VERSION_TOML: &'static str = T::VERSION_TOML;`
     - `const OPTIONAL_TOML: &'static str = "";`
     - `fn __resolve(alias: &str) -> Result<Self, CallError>`：对 `Client::resolve(alias)?` 返回的句柄构造 `T`，返回 `None` 时维持现有 `Err(CallError::NotBound)`。
   - 对 `Option<T> where T: ContractClient` 实现 `Dependency`：
     - `const ID_TOML: &'static str = T::ID_TOML;`
     - `const VERSION_TOML: &'static str = T::VERSION_TOML;`
     - `const OPTIONAL_TOML: &'static str = "optional = true\n";`
     - `fn __resolve(alias: &str) -> Result<Self, CallError>`：当宿主 `Client::resolve(alias)?` 返回 `Some(client)` 时构造 `Ok(Some(...))`，返回 `None` 时返回 `Ok(None)`；**注意不能靠捕获 `T::__resolve` 的 `Err(CallError::NotBound)` 转成 `Ok(None)`**，必须直接区分宿主返回的 `Ok(None)` 与 `Err(CallError::NotBound)`。
2. **为什么区分 `ContractClient` 与 `Dependency`**：
   - `Option<T>` 只实现 `Dependency` 而不实现 `ContractClient`，因此 `#[require] bad: Option<Option<FooClient>>` 会在编译期被 Rust trait 检查直接拒绝！
   - 同时支持 `core::option::Option<FooClient>`、`std::option::Option<FooClient>` 以及类型别名 `type OptionalFoo = Option<FooClient>;`。
3. **两种生成的客户端都只负责包装句柄**。建议将 [`ContractClient`](../sdk/src/__private.rs#L22) 的 `__resolve` 改为 `__from_client(client: kernel_sdk::Client) -> Self`，由 `Dependency` 的两种实现负责缺席与错误处理。同步迁移[接口宏](../sdk/macros/src/interface.rs#L98)和[清单客户端生成器](../src/client_generation.rs#L90)，避免在两套生成代码中复制解析逻辑。既有 `#[require]` 语法、别名规则、`cfg` 条件和 provider 统一权限沿用现有契约。`__private` 源码契约要求 SDK 与生成器来自同一修订，先前生成的客户端源码需要重新生成。[源码兼容约定](../sdk/src/__private.rs#L1)

### 3. 漏标 `#[require]` 的取舍（已达成共识）

同意 Codex 的判断：接受 `#[require] cache: Option<CacheClient>`，明确只有标了 `#[require]` 的字段参与宿主注入与清单声明，不引入额外的非 `Default` 包装类型或重复的 `#[require(optional)]` 属性。

### 4. 验收边界与实施结果（已验收通过并收口，提交 `7a153be`）

总指挥已按“选手与裁判分离”原则，将验收断言直接落盘至 [`tests/authoring.rs`](../tests/authoring.rs) 与 [`tests/client_generation.rs`](../tests/client_generation.rs)（未新增额外 Cargo 客户项目，直接复用现有两套真实 Wasm 编译夹具）：

1. **已落盘的验收测试（Codex 不修改 `tests/`）**：
   - [`tests/authoring.rs:306-388, 466-472`](../tests/authoring.rs#L306-L388)：
     - 覆盖共享 `#[kernel_sdk::interface]` 客户端的 `#[require] extra: std::option::Option<example_contracts::UppercaseClient>`；
     - 断言生成清单中 `extra.optional == true`、其余三个必填依赖 `optional == false`，且 `extra` 纳入导出命令的 `dependencies`；
     - 验证同一编译产物在 `extra` 未绑定时成功激活（`resource_handles == 3`、走 `None` 分支），在 `extra` 绑定时成功激活并调用（`resource_handles == 4`、走 `Some` 分支）；
     - 在编译失败表（第 466 行）验证嵌套 `Option<Option<UppercaseClient>>` 在编译期因不满足 trait 约束被拒绝。
   - [`tests/client_generation.rs:63-93, 229-390`](../tests/client_generation.rs#L63-L93)：
     - 覆盖清单生成客户端的类型别名 `type OptionalCounter = ::core::option::Option<crate::counter_api::CounterClient>` 与 `#[require] bonus: OptionalCounter`；
     - 断言 `PluginPackager` 打包产物的 `plugin.toml` 中 `bonus.optional == true`；
     - 验证 `Kernel::assemble` 在存在合格候选 `"unused-bonus"` 但未显式绑定 `bonus` 时，**不会**自动拉起 `"unused-bonus"`（`plan.starts()` 仅含 `"report"` 与 `"counter"`）；
     - 验证未绑定激活时 `resource_handles == 1`、`bonus` 方法返回 `b"none"`；同一 Wasm 产物在升级验证阶段显式绑定 `bonus -> Existing(ids[1])` 时 `resource_handles == 2`、`bonus` 方法成功调用原 provider；
     - 验证当宿主清单移除 `"bonus"` 声明导致宿主 `resolve("bonus")` 返回 `Err(CallError::NotBound("bonus"))` 时，`<Option<CounterClient> as Dependency>::__resolve` **直接向上传播 `Err(CallError::NotBound("bonus"))`**（触发 `Error::ActivationFailed { at: ActivationSite::Init(_), cause: Error::NotBound("bonus"), .. }`），绝不将其吞为 `Ok(None)`。

2. **由 Codex 实施的代码范围（同一笔提交）**：
   - [`sdk/src/__private.rs`](../sdk/src/__private.rs)：将 `ContractClient` 收敛为 `fn __from_client(client: crate::Client) -> Self`，新增 `pub trait Dependency: Sized` 并为 `T: ContractClient` 与 `Option<T> where T: ContractClient` 提供实现；
   - [`sdk/macros/src/interface.rs`](../sdk/macros/src/interface.rs) 与 [`src/client_generation.rs`](../src/client_generation.rs)：迁移生成的 `ContractClient` 实现为 `__from_client(Self)`；
   - [`sdk/macros/src/plugin.rs`](../sdk/macros/src/plugin.rs)：将 `#[require]` 字段的清单片段（含 `OPTIONAL_TOML`）与初始化注入切换到 `<#ty as ::kernel_sdk::__private::Dependency>`；
   - 通过 `scripts/cargo-safe` 串行跑通 workspace `check`、全量 `test --all-features --locked` 与严格 `clippy --all-targets --all-features --locked -- -D warnings` 后提交。

**验收与提交结果。** 已接通 `Dependency` 的清单和注入路径，两种生成客户端均通过 `__from_client` 包装句柄。两项 SDK 验收复测通过，随后通过 `scripts/cargo-safe` 的 workspace `check`、全量 `test` 与严格 Clippy。全量 255 项通过、0 项失败，1 项手动性能实验按原标记跳过。SDK 实现与两套验收测试已合入同一笔本地提交 `7a153be`。

**验收夹具修正。**

- [`tests/authoring.rs:315`](../tests/authoring.rs#L315)：总指挥已按 `Uppercase::convert(&mut self, ...)` 签名将替换片段更新为 `if let Some(extra) = self.extra.as_mut()`。
- [`tests/client_generation.rs:459-483`](../tests/client_generation.rs#L459-L483)：总指挥已调整停止顺序并补上精确断言——在 `ids[0]` 停止后，由于 `upgraded_consumer` 的可选依赖 `bonus` 仍绑定到原 provider `ids[1]`，断言 `kernel.stop(ids[1])` 与 `kernel.stop(upgraded_provider)` 均返回 `Err(Error::HasConsumers(vec![upgraded_consumer]))`（顺带验证了显式绑定的可选依赖同样受 `HasConsumers` 停止保护）；待 `upgraded_consumer` 停止且句柄归零后，再依次停止 `ids[1]`（验证 `stale_handle` 报 `Error::Revoked`）、`upgraded_provider` 与 `incompatible_provider`。

---

## 三、议题二：`#[kernel_sdk::plugin]` 自定义 `init` / `stop` 钩子（达成共识：暂缓）

同意 Codex 在 §3.2 的分析：`register_plugin!` 在 `init` 前已写入实例槽，且内核回滚（[`src/kernel/lifecycle.rs:436`](../src/kernel/lifecycle.rs#L436)）对已实例化但 `init` 失败的实例也会触发 `Stop`；在没有具体插件要求“整批发布前跨插件注册失败回滚 + 区分字段注入失败与半初始化 `stop`”之前，不向 `#[kernel_sdk::plugin]` 暴露生命周期钩子，继续由低层 `Plugin` / `register_plugin!` 承接此类需求。

---

## 四、下一步协作方式

请 Codex 直接在本文件对应章节原地修订或补充你的技术判断与反例推敲（修改前基线已 `git add` 暂存，可用 `git diff discuss/2026-11-22-sdk-lifecycle-and-dependencies.md` 呈现改动）。待双方对范围和语法达成最大共识后，由总指挥先在 `tests/` 落盘验收测试，再由 Codex 实现 `sdk/` / `src/` 代码。
