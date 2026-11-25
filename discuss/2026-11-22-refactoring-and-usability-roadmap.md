# `ostler` 迈向实际可用的重构与演进路线图

日期：2026-11-22  
参与者：总指挥、Codex（Astra）  
原则：**支持对阻碍功能落地的既有结构直接重构，拒绝在旧假设上打旁路补丁或维护双轨状态**；首次发布前不背负无意义的旧内部接口兼容包袱。

---

## 一、总体诊断：为什么需要重构而不是继续打补丁？

当前 `ostler` 的内部实现建立在两个早期的隐含假设之上：
1. **“所有运行实例（`InstanceId`）都必然是一个由 `ArtifactId` 实例化出来的 Wasmtime `Store`（`Guest`）”**（写死在 [`src/kernel/state.rs:80-95`](../src/kernel/state.rs#L80-L95) 的 `Entry` 和 [`src/kernel/slot.rs:18-21`](../src/kernel/slot.rs#L18-L21) 的 `GuestSlot` 中）。
2. **“按需规划（不编译 Wasm 只看清单）只能通过预生成的 `plugins.toml` 集合索引进入，而单包目录入口 `register` 必须立即同步编译且独占 `&mut Kernel`”**（分裂在 [`src/package/collection.rs`](../src/package/collection.rs)、[`src/package/registry.rs`](../src/package/registry.rs) 与 [`src/kernel/artifact.rs`](../src/kernel/artifact.rs) 中）。

如果不打破这两个底层结构假设就去补“宿主向插件提供能力”或“单包延迟加载/非阻塞编译”，就会被迫在 `Kernel` 里引入第二套“宿主回调表”和第三套“延迟包注册表”，导致权限校验、装配、停止排空和快照查询全部出现双轨分支。

因此，接下来计划按以下 **四个阶段** 逐步讨论与重构推进：

---

## 二、分阶段重构与演进计划

### 阶段一：重构实例执行槽与来源模型 —— 引入一等的受控宿主能力提供者（Host Provider）

#### 1. 解决什么实际问题
目前插件处于完全封闭的纯计算孤岛（无 WASI、无宿主服务），除了接收 64 KiB 输入字节并返回字节外，无法按需读取宿主状态、输出结构化日志或调用宿主原生能力，无法承接真实业务扩展。

#### 2. 现有代码哪里阻碍了它（拒绝旁路补丁）
- [`src/kernel/state.rs:80-95`](../src/kernel/state.rs#L80-L95)：`Entry` 强绑定 `artifact: ArtifactId` 与 `slot: Arc<GuestSlot>`。
- [`src/kernel/slot.rs:18-21`](../src/kernel/slot.rs#L18-L21)：`GuestSlot` 内部写死 `AsyncMutex<Option<Guest>>`。
- [`src/kernel/calls.rs:298-323`](../src/kernel/calls.rs#L298-L323) 与 [`src/kernel/lifecycle.rs:184-253`](../src/kernel/lifecycle.rs#L184-L253)：激活和调用直接假设目标是 Wasm `Guest`。
- **为什么不能另建一张 `host_callbacks` 表**：一旦旁路，宿主能力就无法复用 `InstanceId` 代际身份、`AssemblyRequest` 的 `allow_start` / `allow_existing` 装配选择、`ProviderChoice` 歧义消解、`InvocationScope` 命令级依赖复核、`HasConsumers` 停止保护以及 `Reservation` 排空屏障。

#### 3. 建议的重构方向
- **不改 [`wit/plugin.wit`](../wit/plugin.wit)**：Guest 侧依然通过 `resolve(alias) -> capability` 和 `capability.call(method, payload)` 调用，使用现有的 `#[require] host_svc: ServiceClient` 或 `Option<ServiceClient>`。
- **在 `src/kernel/` 中统一抽象“实例执行后端（Backend / Slot）”**：
  - 将 `GuestSlot` 重构为通用的独占执行槽（例如内部持有 `Backend::Wasm(Guest)` 或 `Backend::Host(Box<dyn HostProvider>)`）；
  - 宿主原生提供者同样携带经过 `Manifest::validate()` 的权威 `Manifest`（声明 `id`、`version`、`provides.<cap>.commands.<method>`），在 `Kernel` 中登记后可获得一等的身份（或直接作为已就绪的 `InstanceId` / 可装配的候选源）；
  - 调用宿主提供者时，复用**完全相同**的准入链路（`check_request` 载荷上限、`check_deadline`、`charge_nested` 委托预算、`admission` 重入与 `Phase::Running` / `Reservation` 检查、独占槽锁、`in_flight` 标记与 `StageGuard` 观测），仅在最后一跳执行宿主的 Rust 处理函数（同步或 `async`）而非进入 Wasmtime `Store`。

#### 4. 第二步落地契约：受控宿主能力提供者（`HostProvider` + 执行槽重构，已验收通过并收口，提交 `7bd9e01`）

双方已就公开签名、同步回调、执行槽重构与 panic 隔离边界达成一致，总指挥已将 5 项裁判验收测试落盘至 [`tests/host_provider.rs`](../tests/host_provider.rs)（Codex 不修改 `tests/`）：

1. **公开 API（[`src/kernel/mod.rs`](../src/kernel/mod.rs) 及 [`src/lib.rs`](../src/lib.rs) 导出）**：
   - 新增 trait：
     ```rust
     pub trait HostProvider: Send + 'static {
         fn call(
             &mut self, capability: &str, method: &str, payload: &[u8],
         ) -> std::result::Result<Vec<u8>, Vec<u8>>;

         fn stop(&mut self) -> std::result::Result<(), Vec<u8>> {
             Ok(())
         }
     }
     ```
     - **为什么用 `&mut self`**：`ExecutionSlot` 的异步互斥锁已经保证单实例独占访问，给 `&mut self` 可让宿主提供者直接维护内部可变状态，不必强迫调用方再包一层 `Mutex`。
     - **为什么返回 `Result<Vec<u8>, Vec<u8>>` 而非 `crate::Result<Vec<u8>>`**：`Ok(bytes)` 为业务响应，`Err(bytes)` 映射为 `Error::Application(bytes)`（两者均受 `limits.max_payload_bytes` 约束）；这样宿主回调无法伪造 `Error::Reentrant`、`Error::Revoked` 或其他实例的 `Error::Fault` 等内核内部错误。
     - **闭包便利实现**：为 `F: FnMut(&str, &str, &[u8]) -> std::result::Result<Vec<u8>, Vec<u8>> + Send + 'static` 提供 blanket `impl HostProvider for F`，简单无清理逻辑的宿主能力可直接传闭包。
   - 新增登记入口：
     ```rust
     pub fn register_host(
         &mut self,
         name: impl Into<String>,
         manifest: Manifest,
         provider: impl HostProvider,
     ) -> Result<InstanceId>
     ```
     - 校验 `validate_name(&name)?` 与 `manifest.validate()?`。
     - **首版强制禁止宿主提供者声明依赖**：若 `!manifest.dependencies.is_empty()`，返回 `Error::InvalidManifest("host providers cannot declare dependencies".into())`（首版不提供反向调用通道，保持与同步回调边界一致）。
     - 在 `state` 锁内检查活实例名额（`max_instances`，含 `Initializing`/`Ready`/`Running`/`Stopping`）与重名（`DuplicateInstance`），成功后直接写入 `Phase::Running` 实例并返回 `InstanceId`。
     - **不绕过既有授权**：`register_host` 只创建运行中实例，不隐式授予 `BehaviorPolicy` 的 `existing_instances` 复用许可；受限 `Kernel` 仍需显式调用 `kernel.grant_existing(host_id)` 或在策略中开启 `allow_existing_instances()` 才能在 `AssemblyRequest::allow_existing` 或 `activate` 中被引用。

2. **内部重构边界（不引入旁路表）**：
   - [`src/kernel/state.rs`](../src/kernel/state.rs#L80)：将 `Entry.artifact: ArtifactId` 重构为私有 `InstanceOrigin::Wasm(ArtifactId) | Host`；[`unload_artifact`](../src/kernel/artifact.rs#L85) 仅匹配 `InstanceOrigin::Wasm(artifact)`。
   - [`src/kernel/slot.rs`](../src/kernel/slot.rs#L18)：将 `GuestSlot` / `GuestGuard` 重构为通用的 `ExecutionSlot` / `ExecutionGuard`，内部持有 `AsyncMutex<Option<Backend>>`，其中 `enum Backend { Wasm(Guest), Host(Box<dyn HostProvider>) }`。
   - [`src/kernel/calls.rs`](../src/kernel/calls.rs#L298)：将 `run_guest` 重构为公共执行流程 `run_instance`（统一处理命令校验 `entry.manifest.command`、`in_flight` 置位/复位、边界 `check_deadline`、响应与业务错误字节限长 `max_payload_bytes`，以及 `Error::Fault` 触发的 `*slot = None` + `self.end` 隔离）。
   - **Panic 隔离策略（重点确认）**：
     - 对同步调用 `provider.call(...)` 与 `provider.stop()` 使用 `std::panic::catch_unwind(std::panic::AssertUnwindSafe(...))` 捕获 unwind；
     - 一旦宿主回调 panic，统一转为 `Error::Fault { instance: id, kind: FaultKind::Trap, message }`（消息按 UTF-8 字符边界截断至 1024 字节，与 [`src/component.rs:239`](../src/component.rs#L239) 一致），经公共 fault 路径立即释放 `*slot = None`、将实例标记为 `Phase::Ended` + `Termination::Faulted`、复位 `in_flight = false`，并把 `CallError::Fault` 干净返回给调用方 Wasm 插件（不破坏 Wasm 调用方的 `Store` 或毒化内核互斥锁）。
   - [`src/kernel/lifecycle.rs`](../src/kernel/lifecycle.rs#L411)：`stop(host_id)` 完全复用 `HasConsumers` 检查、`Reservation` 排空与 `cleanup_one`；`provider.stop()` 返回 `Err(bytes)` 或 panic 时均按既有停止契约释放槽位并记为 `Termination::Faulted`（`Err(bytes)` 经 `end()` 保留错误类别 `Error::Application(Vec::new())` 不留业务载荷）。

3. **已落盘的裁判验收测试（[`tests/host_provider.rs`](../tests/host_provider.rs)，Codex 不修改 `tests/`）**：
   - `wasm_consumer_dynamically_queries_host_provider_and_tracks_state`：有状态 `HostProvider` 结构体（`&mut self` 计数 + 键值查询）与 `FnMut` 闭包提供者；Wasm 消费者通过标准 `resolve` + `capability.call` 动态查数，不改 WIT，覆盖业务 `Ok` 与 `Err(bytes)`；
   - `register_host_enforces_validation_quota_reuse_and_authorization`：拒绝含 `dependencies` 的清单与非法名称；校验 `DuplicateInstance`、`max_instances = 1` 额度、停止后（历史仍保留）同名重新登记及旧句柄报 `Revoked`；受限 `Kernel` 下验证未授权 `Existing` 在 `assemble` 报 `BehaviorDenied`、在 `activate` 提交阶段直接报 `BehaviorDenied`，`grant_existing` 后 `plan.reused()` 命中并可正常装配调用；
   - `host_provider_enforces_manifest_dispatch_deadline_and_payload_limits`：未声明命令报 `UnknownCommand`（不进入回调）；宿主返回后按 **unwind → 期限复核 → 载荷限长** 顺序检查，覆盖请求/成功响应/业务错误超长在直接调用时返回 `Error::PayloadTooLarge`、经 Wasm 转发时返回 `Error::RemotePayloadTooLarge`，以及超时返回 `Error::DeadlineExceeded`；
   - `host_provider_call_panic_is_isolated_and_preserves_wasm_consumer`：区分两端验证可展开 panic 隔离（对象析构在状态锁外执行，Rust abort 模式除外）：① 直接调用多字节 UTF-8 超 1024 字节 panic 消息截断为 `Error::Fault { instance: host_id, kind: FaultKind::Trap, .. }`，实例终态 `Ended + Faulted`、`in_flight == false`、对象立即析构、旧句柄报 `Revoked`；② Wasm 消费者委托 panic 经 WIT 映射为 `Error::Runtime`，且同一 Wasm 消费者随后执行本地 `echo` 仍正常返回（证明其 `Store` 未受损）；
   - `host_provider_stop_protection_business_error_and_panic_isolation`：有消费者绑定时 `stop(host_id)` 报 `HasConsumers`；消费者停止后正常 `stop` 触发 `HostProvider::stop()` 并归入 `Clean` 且撤销旧句柄；分别验收 `stop()` 返回合规 `Err(bytes)`（快照保留 `Application(Vec::new())`）、超长 `Err(bytes)`（返回并记录 `PayloadTooLarge`）以及 `stop()` panic（多字节 UTF-8 截断为 `Fault` 并析构对象）。
   - **实施要求**：请 Codex 实现 `src/` 改动，通过 `scripts/cargo-safe` 全量 `check`、`test --workspace --all-features --locked` 与严格 `clippy --workspace --all-targets --all-features --locked -- -D warnings` 后，将实现与 `tests/host_provider.rs` 一并提交。

**验收收口。** `7bd9e01` 包含实现、五项验收和已修正的装配调用。验收分别传入 `request.clone()` 和 `request`，并确认 `grant_existing` 成功。[实现入口](../src/kernel/host.rs#L40)、[验收调用](../tests/host_provider.rs#L256)

---

### 阶段二：重构包加载与编译边界 —— 解耦“无状态编译”与“内核登记”，统一“单包目录延迟候选”

#### 1. 解决什么实际问题
1. **单包目录无法按需加载**：真实应用往 `plugins/foo/` 放了一个打包好的插件目录（含 `plugin.toml` 和 `plugin.wasm`），现在若不重跑全量 `build_collection_index` 生成 `plugins.toml`，就只能调 `kernel.register("plugins/foo")` 立即同步编译，无法只读 `plugin.toml` 参与 `assemble` 按需规划。
2. **MiB 级真实插件编译阻塞事件循环**：`Component::new` 编译与 `&mut Kernel` 锁死在 [`Kernel::install`](../src/kernel/artifact.rs#L25-L68) 中，编译期间宿主无法 `poll` 推进已有实例的在途请求。

#### 2. 现有代码哪里阻碍了它
- [`src/package/collection.rs:125-151`](../src/package/collection.rs#L125-L151)：`PackageRef` 被封闭在 `collection.rs` 内，只能从 `plugins.toml` 构造，强制要求预先存在 `digest: [u8; 32]`。
- [`src/kernel/artifact.rs:29-68`](../src/kernel/artifact.rs#L29-L68)：`install_profiled` 同时做无状态的 `Component::new` + `Guest::validate` 和有状态的 `state.artifacts.insert`。
- [`src/assembly/activation.rs:86, 137, 151`](../src/assembly/activation.rs#L86)：`prepare_activation` 中存在历史叠加的 3 次重复图校验。

#### 3. 建议的重构方向
1. **将 [`PackageRef`](../src/package/collection.rs#L133) 提升为通用的“未编译包声明快照”**：
   - 支持直接从单个包目录只读 `plugin.toml` 构造 `PackageRef`（此时 `digest: None`，不读 `plugin.wasm`、不编译）；从 `PluginCollection` 构造时则携带 `digest: Some([u8; 32])`。
   - 在 `prepare_package` 真正选中该包时：读取 `plugin.wasm`，若 `digest` 存在则校验 SHA-256，并**统一通过 `Manifest::from_wasm` 校验组件内嵌清单与 `PackageRef.manifest` 一致**后编译或复用已有 `ArtifactId`。
2. **拆分“组件编译 (`CompiledArtifact`)”与“向 `Kernel` 登记 (`install_compiled`)”**：
   - 利用 `wasmtime::Engine` 本身 `Clone + Send + Sync` 的特性，允许从 `Kernel` 获取轻量编译器句柄（或 `&Kernel` 方法），在不借用 `&mut Kernel`、不锁 `State` 的情况下完成字节限长、清单校验、`Component::new` 编译与 `Guest::validate` ABI 校验，产出 `CompiledArtifact`；
   - `Kernel::install_compiled(&mut self, artifact)` 仅做名额检查并分配 `ArtifactId`（微秒级）；原有的 `Kernel::install(&mut self, manifest, bytes)` 退化为两者的同步组合。
   - 同时清理 `prepare_activation` 中的冗余图校验。

#### 4. 第一步落地契约：单包目录延迟候选（`PackageRef::read`，已验收通过并收口，提交 `35dc1a0`）

采纳 Codex 的顺序与边界建议：**先单独交付“单包目录延迟候选”**；编译与登记解耦单独立项，图校验暂按现有边界保留。Codex 已在 `[针对项目的实现]` 确认全部契约细节，总指挥已将 4 项验收测试直接落盘至 [`tests/collections.rs:630-852`](../tests/collections.rs#L630-L852)：

1. **公开 API**：在现有 [`PackageRef`](../src/package/collection.rs#L133) 上新增 `PackageRef::read(directory: impl AsRef<Path>) -> Result<Self, ManagementError>`（不引入新的顶层类型）。
   - 使用 `std::path::absolute(directory)` 固定包目录路径（与 [`Kernel::register`](../src/package/registry.rs#L79) 和 [`BehaviorPolicy::allow_package_directory`](../src/policy.rs#L115) 保持一致，不因 `canonicalize` 与相对路径授权失配）。
   - 仅调用有界读取 `plugin.toml`（64 KiB、普通文件、UTF-8、`Manifest::parse`），**绝不打开或检查 `plugin.wasm`**。
   - `PackageRef::read` 属于宿主显式 IO 辅助（同 `PluginCollection::read` 和 `read_package_manifest`）；目录授权在 `Kernel::assemble`（`source_manifest`）和 `Kernel::prepare_package` 时按 `BehaviorPolicy` 校验。
2. **无摘要快照的准备与复用语义（[`src/package/registry.rs`](../src/package/registry.rs#L172)）**：
   - `PackageSnapshot` 内部区分有索引摘要（`digest: Some([u8; 32])`，来自 `PluginCollection`）与无索引摘要（`digest: None`，来自 `PackageRef::read`）。
   - 索引路径保持现有的“已验证同来源快速复用”不变；
   - 无摘要路径在 `prepare_package` 被选中时**每次都必须有界读取 `plugin.wasm`、计算 SHA-256、并校验 `Manifest::from_wasm(&bytes) == *package.manifest()`**（不匹配或缺少内嵌清单时报错，不改变 `Kernel::register` 允许外部手写清单且 `verified: false` 的既有契约）：
     - 若 `state.packages` 已有同 `PackageId` 但实际 `digest` 或 `manifest` 不同，报 `ManagementError::PackageContentConflict`；
     - 若 `digest` 与 `manifest` 均匹配，则复用既有 `ArtifactId`（将新目录补记进 `directories` 并将 `verified` 置 `true`），报告为 `reused`；
     - 否则经 `install_profiled` 编译并登记为 `verified: true`。
   - 单次 `prepare_activation` 批次内若多个实例引用同一个 `PackageRef` 快照，按本地快照身份去重，只读取校验一次。
3. **`ProviderChoice` 指纹语义（[`src/assembly/choice.rs`](../src/assembly/choice.rs#L119)）**：
   - 采纳 Codex 意见：为每个无摘要的 `PackageRef` 快照分配进程内唯一本地身份（例如 `LocalIdentity::Package(u64)`，在 `ChoiceKey` 中使用独立 tag 区分于索引包与 `ArtifactId`）。
   - 效果：① 含无摘要单包候选的歧义，`ProviderChoice::persistent_parts()` 返回 `None`（绝不伪装成内容寻址的持久化选择）；② 同一进程内使用同一个 `PackageRef` 快照重新规划时，`ambiguity.choose(...)` + `with_provider_choices(...)` 正常命中；③ 不同目录或重新读取得到的不同 `PackageRef` 快照不会共享旧选择。
4. **已落盘的裁判验收测试（[`tests/collections.rs:630-852`](../tests/collections.rs#L630-L852)，Codex 不修改 `tests/`）**：
   - `directory_package_ref_defers_wasm_io_and_executes_without_collection_index`：未选候选仅有 `plugin.toml`（无 `plugin.wasm`），无 `plugins.toml`，选中包正常规划、准备、调用与停止；
   - `directory_package_ref_reports_missing_wasm_and_manifest_mismatch_on_prepare`：选中包缺 `plugin.wasm`（`ManagementError::Io`）与内嵌清单不匹配（`ManagementError::Collection(CollectionError::ManifestMismatch)`）均在 `prepare_activation` 的 `PackageLoadingFailed` 报告中暴露；
   - `directory_package_ref_rehashes_on_prepare_for_reuse_and_conflict`：同内容异目录在 `max_artifacts = 1` 下复用同一 `ArtifactId`；将已验证目录的 `plugin.wasm` 替换为同内嵌清单、不同字节的合法组件后再次准备，触发 `ManagementError::PackageContentConflict`；
   - `directory_package_ref_choices_are_local_non_persistent_and_require_directory_grant`：未授权目录在 `assemble` 阶段报 `AssemblyError::Kernel(Error::BehaviorDenied { .. })`；歧义选择 `persistent_parts().is_none()`，同快照重规划命中 `BindingReason::ProviderChoice`，重读新快照后旧选择失效。
   - **实施要求**：请 Codex 实现 `src/` 改动，通过 `scripts/cargo-safe` 全量 `check`、`test --all-features --locked` 与严格 `clippy --all-targets --all-features --locked -- -D warnings` 后，将实现与 `tests/collections.rs` 一并提交。

#### 5. 第三步落地契约：无状态组件编译（`ArtifactCompiler` + `CompiledArtifact`）与内核登记解耦（已验收收口，提交 `a71efea`）

双方已就独立编译句柄、跨内核校验顺序、既有 `install` 快失败顺序与 profiler 归属达成一致，总指挥已将 4 项裁判验收测试落盘至 [`tests/compilation.rs`](../tests/compilation.rs)（Codex 不修改 `tests/`）：

1. **为什么必须引入独立句柄 `ArtifactCompiler`，而不是仅加 `Kernel::compile(&self, ...)`**：
   - 若只有 `Kernel::compile(&self, ...)`，编译期间仍借用 `&Kernel`，宿主在 Rust 借用规则下无法同时调用 `kernel.poll(...)` / `kernel.submit(...)`（均需 `&mut Kernel`），依然阻塞事件循环。
   - 利用 `wasmtime::Engine` 本身 `Clone + Send + Sync` 的特性，通过 `Kernel::compiler(&self) -> ArtifactCompiler` 产出脱离 `&Kernel` 与 `State` 锁的轻量编译句柄，宿主可自由送入自己的工作线程 / `spawn_blocking` 池编译，同时在主循环持续驱动 `Kernel::poll`，且严格遵守“库内不隐式起后台线程、不绑定异步执行器”的不变量。

2. **公开 API（[`src/kernel/artifact.rs`](../src/kernel/artifact.rs) 实现，[`src/lib.rs`](../src/lib.rs) 导出）**：
   - 新增类型：
     - `pub struct ArtifactCompiler`（`Clone + Send + Sync + Debug`）：
       - 仅持有 `kernel: u64`、`engine: Engine`、`max_component_bytes: usize`、`profile: ProfileContext`（**不持有 `Arc<Shared>`**，避免编译句柄意外延长 `Kernel` 内部 `State` 与已安装制品的生命周期）。
       - `pub fn compile(&self, manifest: Manifest, bytes: &[u8]) -> Result<CompiledArtifact>`：无锁完成 `manifest.validate()`、`max_component_bytes` 检查（`Error::PayloadTooLarge`）、`Component::new(&self.engine, bytes)`（`Error::ComponentCompile`）与 `Guest::validate(&self.engine, &component)`（`Error::ComponentAbiMismatch`）。
     - `pub struct CompiledArtifact`（`Send + Sync + Debug`，**非 `Clone`**，移动语义消费）：
       - 持有 `kernel: u64`、`manifest: Manifest`、`component: Component`。
       - `pub fn manifest(&self) -> &Manifest`：允许宿主在登记前检查已校验清单。
   - `Kernel` 新增方法：
     - `pub fn compiler(&self) -> ArtifactCompiler`
     - `pub fn install_compiled(&mut self, artifact: CompiledArtifact) -> Result<ArtifactId>`：
       - **跨内核隔离校验**：若 `artifact.kernel != state.kernel`，拒绝登记（拟返回 `Error::UnknownArtifact`，或请 Codex 确认是否沿用该既有变体而不新增 `Error` 变体）。
       - **名额校验**：检查 `state.artifacts.len() >= self.shared.limits.max_artifacts` 返回 `Error::ResourceLimit("artifacts".into())`。
       - 分配 `ArtifactId` 并写入 `state.artifacts`，不占用 `state.packages`（与 `Kernel::install` 一致）。
   - **既有 `Kernel::install(&mut self, manifest, bytes)` 契约不变**：
     - 保留现有 `max_artifacts` 前置快失败顺序（额度满时不浪费 CPU 编译）与完整的 profiler 阶段层级（`Install -> ManifestValidate / Compile / AbiValidate`），内部与 `ArtifactCompiler::compile` 复用同一套无状态编译校验辅助函数。

   - **边界与定稿细则**：
     - 跨 `Kernel` 传入 `CompiledArtifact` 沿用 `Error::UnknownArtifact`（在 `install_compiled` 文档中明确说明），且**先核对 Kernel ID 再检查 `max_artifacts` 名额**（目标 Kernel 已满时仍返回 `UnknownArtifact`）。
     - 观测：`ArtifactCompiler::compile` 记录归属来源 Kernel 的独立 `ManifestValidate`、`Compile`（仅计 `Component::new`）与 `AbiValidate`（`parent == None`，在工作线程调用时捕获 tracing 上下文）；`install_compiled` 独立记录 `Install` 并写入 `ArtifactId`；同步 `Kernel::install` 保留 `ManifestValidate -> max_component_bytes -> max_artifacts -> Compile -> AbiValidate` 顺序及共同的 `Install` 父记录。
     - 不引入后台线程、异步 `compile_async` 或取消编译接口；不改动 `prepare_activation` / `PackageRef` 的同步注册与图校验边界。

3. **已落盘的裁判验收测试（[`tests/compilation.rs`](../tests/compilation.rs)，Codex 不修改 `tests/`）**：
   - `background_compilation_does_not_block_kernel_driving_and_registers_cleanly`：静态断言 `ArtifactCompiler` / `CompiledArtifact` 为 `Send + Sync`；用 `Barrier` + `mpsc` 协调工作线程与主线程（无 `sleep`），在工作线程持有编译句柄与编译产物期间主线程正常驱动已有实例，随后 `install_compiled`、`activate`、调用、停止与 `unload_artifact`，并确认不占用 `packages()`；
   - `artifact_compiler_matches_install_validation_and_error_semantics`：覆盖非法清单（`InvalidManifest`）、超 `max_component_bytes`（`PayloadTooLarge`）、非法字节（`ComponentCompile`）与空组件 ABI 不匹配（`ComponentAbiMismatch`）；
   - `install_compiled_rejects_foreign_kernel_before_quota_and_respects_max_artifacts`：跨 `Kernel` 在空槽和满槽（`max_artifacts = 1`）下均报 `Error::UnknownArtifact` 且不消耗目标名额；同 `Kernel` 满槽报 `ResourceLimit`，卸载后可重新登记；
   - `install_preserves_fast_fail_order_and_profiler_records_both_paths`：验证独立编译与 `install_compiled` 的 profiler 阶段记录、归属 `kernel` ID 与 `artifact` 字段；满槽下 `Kernel::install` 依次优先报 `InvalidManifest`、`PayloadTooLarge`、`ResourceLimit`（且不产生新的 `Compile` 记录）；卸载后同步 `install` 保持 `Compile.parent == Some(install.id)`。
   - **验收结果**：工作区 `check`、严格 Clippy、四项编译验收及全量测试均通过。全量 268 项通过、0 项失败，1 项手动性能实验按原标记跳过。`a71efea` 包含实现和裁判验收。

---

### 阶段三：宿主侧类型化调用客户端（Host Client）与 SDK 编解码层演进

#### 1. 解决什么实际问题
- 目前 `#[kernel_sdk::interface]` 和 `generate_guest_client` 只生成 **Guest 侧**的 `FooClient(kernel_sdk::Client)`；**宿主（Host）调插件**反而没有任何类型化客户端，只能手写字符串 `kernel.capability(id, "cap")` + `kernel.submit(&handle, "method", bytes)`。
- 三方（宿主、调用端插件、提供端插件）在多参数业务接口上全部手写 `&[u8]` 编解码样板。

#### 2. 建议的重构方向
- 保持 `wit/plugin.wit` 和 `Kernel::submit` 的底层字节传输不变；
- 为宿主侧提供对称的类型化调用入口（或由 `client_generation` / 接口定义生成绑定 `CapabilityHandle` 的 Host 端调用辅助），并在不破坏无特定序列化格式绑定的前提下，评估 SDK 层的可选类型化编解码辅助。

#### 3. 第四步落地契约：极薄宿主侧类型化客户端生成（`Kernel::capability_exact` + `HostClient` + `generate_host_client`，已验收通过并收口，提交 `4fb6e2d`）

双方已就绑定入口、命名空间隔离、参数所有权与错误文案达成一致，总指挥已将裁判验收测试落盘至 [`tests/host_client.rs`](../tests/host_client.rs)（Codex 不修改 `tests/`）：

1. **边界原则（克制范围）**：
   - **只做纯源码生成与薄绑定，不绑任何序列化格式**（不引入 `serde` / 编解码层，底层继续直接调用 `Kernel::submit(&self.handle, method, payload)`）。
   - **不扩展 `cli/`**（遵守当前仅核心库的范围约束）。

2. **公开 API 定稿**：
   - **常开精确绑定入口**（[`src/kernel/calls.rs`](../src/kernel/calls.rs)，不依赖 `client-generation` feature）：
     - `Kernel::capability_exact(&self, instance: InstanceId, name: &str, version: &str) -> Result<CapabilityHandle>`
     - 与 `Kernel::capability` 共用一次 `state` 锁读取，严格保持错误优先级：**缺失/外来/已淘汰实例 → `Error::Revoked`**；**保留的非 `Running` 实例 → `Error::NotReady`**（优先于版本不匹配）；**运行中实例缺少能力 → `Error::NotBound(name)`**；**已有能力规范 SemVer 字符串（含预发布与构建元数据）不一致 → `Error::Incompatible(name)`**。
   - **常开极薄 trait**（[`src/lib.rs`](../src/lib.rs) 导出，不依赖 `client-generation` feature）：
     ```rust
     pub trait HostClient: Sized {
         const CAPABILITY: &'static str;
         const VERSION: &'static str;

         fn bind(kernel: &Kernel, instance: InstanceId) -> Result<Self>;
         fn handle(&self) -> &CapabilityHandle;
     }
     ```
   - **宿主客户端生成器**（`#[cfg(feature = "client-generation")]`，[`src/client_generation.rs`](../src/client_generation.rs) 实现并由 [`src/lib.rs`](../src/lib.rs) 导出）：
     - `pub fn generate_host_client(manifest: &Manifest, capability: &str, client_name: &str) -> Result<String, ClientGenerationError>`
     - 与 `generate_guest_client` 共用全部输入校验（`ClientGenerationError::InvalidManifest` 文案改为中性的 `"cannot generate a client..."`），按清单原命令顺序发射；
     - 使用**私有具名字段 `handle: ::ostler::CapabilityHandle`**（而非 tuple struct），彻底避免客户端名为 `kernel` 或 `payload` 时在值命名空间与方法形参冲突；
     - 固有方法仅生成清单命令（`payload: ::std::vec::Vec<::core::primitive::u8>`，返回 `::ostler::Result<::ostler::Operation<::std::vec::Vec<::core::primitive::u8>>>`）；`HostClient::bind` 调用 `kernel.capability_exact(instance, Self::CAPABILITY, Self::VERSION)`。

3. **已落盘的裁判验收测试（[`tests/host_client.rs`](../tests/host_client.rs)，Codex 不修改 `tests/`）**：
   - `capability_exact_enforces_priority_and_exact_semver_matching`（常开）：验证外来/已淘汰实例报 `Revoked`、缺能力报 `NotBound`、预发布/构建元数据精确匹配与不匹配报 `Incompatible`、已结束但版本不匹配实例优先报 `NotReady`、停止后旧句柄提交报 `Revoked`，并覆盖 `HostProvider` 与 Wasm 实例；
   - `generation::generate_host_client_validates_inputs_identically_to_guest_generator`：覆盖 `InvalidManifest`、`UnknownCapability`、`InvalidClientName`、`InvalidMethodName`；
   - `generation::generated_host_client_compiles_without_client_generation_feature_and_runs_end_to_end`：离线创建独立宿主 crate（`ostler = { path = ..., default-features = false }`，显式关闭 `client-generation`），真编译并运行含 `echo`/`bind`/`handle`/`type`/`gen` 命令的 `HostApiClient` 以及名为 `kernel`/`payload` 的客户端，端到端覆盖 `HostProvider` 与 Wasm 实例调用、`Clone`/`Debug`/`HostClient::handle`、版本不匹配 `Incompatible`、已结束实例 `NotReady` 与旧句柄 `Revoked`。
   - **验收结果**：工作区 `check`、严格 Clippy、`tests/host_client.rs` 全部 3 项验收（含关闭 `client-generation` 的独立宿主 crate 编译与运行）及全量工作区测试均零警告通过，一并提交为 `4fb6e2d`。

---

### 阶段四：配置、策略与外围冗余瘦身重构

#### 1. 解决什么实际问题
- [`src/policy.rs:132-145`](../src/policy.rs#L132-L145) 的 `allow_package_directory` 采用 `BTreeSet<PathBuf>` 路径字符串精确相等匹配，导致授权了集合目录也无法加载其下的子包目录，实际使用中形同虚设（连示例都只能开 `allow_package_loading()` 全放行）。
- [`policy-macros/`](../policy-macros/) 独立过程宏 crate、[`LimitAllowance`](../src/limits/overrides.rs#L36-L44) 的繁琐规则、以及 [`Profiler`](../src/profiler.rs) 与 [`observation.rs`](../src/observation.rs) 的双轨观测，在核心库中占比过重。

#### 2. 建议的重构方向
- 修正目录授权语义（如使集合/父目录授权对其声明的受控相对子包目录真正生效，或简化 `BehaviorPolicy`）；
- 审视并裁剪不必要的配置/策略层级，让核心库保持紧凑。

---

## 三、本轮收口记录

本轮面向“实际可用”的四项核心库改造已全部完成验收并提交（每步均通过 `scripts/cargo-safe` 全量 `check`、`test --workspace --all-features --locked` 与严格 `clippy --workspace --all-targets --all-features --locked -- -D warnings`）：

1. **单包目录延迟候选（`PackageRef::read`）**：`35dc1a0`（[`tests/collections.rs`](../tests/collections.rs#L630)）
2. **受控宿主能力提供者（`HostProvider` + `ExecutionSlot` 重构）**：`7bd9e01`（[`tests/host_provider.rs`](../tests/host_provider.rs)）
3. **无状态组件编译与登记解耦（`ArtifactCompiler` + `CompiledArtifact`）**：`a71efea`（[`tests/compilation.rs`](../tests/compilation.rs)）
4. **宿主侧类型化客户端与精确能力绑定（`Kernel::capability_exact` + `HostClient` + `generate_host_client`）**：`4fb6e2d`（[`tests/host_client.rs`](../tests/host_client.rs)）

**阶段四（配置、策略与外围冗余瘦身重构）决定暂缓**：外围模块裁剪属破坏性公共 API 清理，当前不阻塞核心库使用；`BehaviorPolicy::allow_package_directory` 路径授权语义留待实际接入受限目录白名单时按需单独立项处理。本路线图文档至此归档收口。
