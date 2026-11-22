# `ostler` 库代码全量功能实质评估与下一步收口

日期：2026-11-22  
撰写：总指挥（供总指挥与 Codex / 实现侧对齐库代码现状与后续边界）  
范围：**仅限库代码**（[`src/`](../src/)、[`sdk/`](../sdk/)、[`policy-macros/`](../policy-macros/)、[`wit/plugin.wit`](../wit/plugin.wit)、[`tests/`](../tests/)），不涉及文档主题或 CLI 外壳。

---

## 一、已实现核心机制评估：为什么这样做 & 必要性判断

### 1. 宿主驱动模型与 `Operation` 观察者分离
- **源码定位**：[`src/kernel/mod.rs`](../src/kernel/mod.rs#L47-L50)、[`src/kernel/calls.rs`](../src/kernel/calls.rs#L127-L196)、[`src/kernel/slot.rs`](../src/kernel/slot.rs#L18-L75)、[`src/operation.rs`](../src/operation.rs#L26-L125)
- **代码是怎么做的**：
  - `Kernel` 不绑定 Tokio 或 smol 执行器，内部用 `work: FuturesUnordered<BoxFuture<'static, ()>>` 持有所有异步状态推进任务（批次 `activate`、单实例 `stop`、每实例一个的 `run_queue` 消费循环），由宿主调用 `Kernel::poll`（每次最多连续完成 32 个就绪 future 后 `wake_by_ref` 让出）或 `Kernel::drive().await` 推进。
  - `activate` / `submit` / `stop` 不直接把执行 guest 逻辑的 `Future` 返回给调用方，而是通过 `Completion::pair` 创建一对 `(Operation<T>, Completion<T>)`，内部用 `AtomicU8` 维护 `QUEUED (0) -> STARTED (1) -> FINISHED (2) / CANCELLED (3)` 状态机。
- **为什么要这样做（解决什么实质问题）**：
  - **防止 Rust async Future Drop 撕裂有状态 Wasm Store**：如果让调用方直接 `.await` 执行 Wasm 调用的 Future，一旦调用方使用 `select!` 超时或中途丢弃 Future，正在运行的 Wasm 实例就会在任意 `.await` 点（例如 `fuel_async_yield_interval` 周期让出点、或跨插件嵌套调用点）被强行析构，导致 `Store<HostState>` 和内核实例状态处于半途损坏的不一致状态。把执行体锁在 `Kernel.work` 内，让 [`Operation::cancel`](../src/operation.rs#L48-L62) 通过 `compare_exchange(QUEUED, STARTED)` **只允许取消尚未进入 Wasm 执行的排队任务**，一旦 `STARTED` 就必须在 fuel 预算内执行完毕或因 trap 进入 `Faulted` 隔离。
  - **防止单实例多调用链死锁（根调用 FIFO 排队 vs. 嵌套调用非阻塞 `try_lock`）**：每个实例对应一个独立的 `Store<HostState>`，由 [`GuestSlot`](../src/kernel/slot.rs#L18-L21)（`AsyncMutex<Option<Guest>>`）保证独占借用。外部根调用在 [`run_queue`](../src/kernel/calls.rs#L325-L414) 中排队等待时**不持有任何 `GuestSlot` 锁**；而当插件 A 已经持有自己的 `GuestGuard`、通过 [`Shared::invoke`](../src/kernel/calls.rs#L273-L296) 嵌套调用插件 B 时，代码使用 `slot.try_lock().ok_or(Error::Busy)?` 非阻塞获取 B 的槽，并用 `context.chain.contains(&target.instance)` 拦截同链回环（`Error::Reentrant`）。如果允许嵌套调用在已持有 A 锁的情况下 `.await` 等待 B 锁，一旦多条调用链交叉等待就会直接死锁。
- **必要性评估**：**绝对必要，设计极其扎实**。用不到 600 行代码从根源上消除了嵌入式异步插件宿主的三大隐患（绑定运行时、Future 取消破坏 Store 状态、跨插件调用死锁）。

---

### 2. 批次激活的 `Phase::Ready` 同批隔离与停止的 `Reservation` 排空屏障
- **源码定位**：[`src/kernel/lifecycle.rs`](../src/kernel/lifecycle.rs#L136-L321)、[`src/kernel/lifecycle.rs`](../src/kernel/lifecycle.rs#L427-L540)、[`src/kernel/calls.rs`](../src/kernel/calls.rs#L238-L271)
- **代码是怎么做的**：
  - **激活二阶段发布（`Initializing -> Ready -> Running`）**：[`activate`](../src/kernel/lifecycle.rs#L136-L290) 持有 `shared.lifecycle` 异步锁，按拓扑顺序依次对每个实例执行 `Guest::instantiate` 和 `Invocation::Init`。单个实例 `init` 成功后先置为 `Phase::Ready`（携带同一个 `batch` 号），直到本批全部实例都成为 `Ready`，才在 `Publish` 临界区一次性全部翻转为 `Phase::Running`。若中途任一实例失败，[`rollback`](../src/kernel/lifecycle.rs#L292-L321) 按逆序对本批已创建实例执行 `cleanup_one`，并返回带结构化定位的 [`Error::ActivationFailed { at, cause, cleanup }`](../src/error.rs#L111-L117)。
  - **停止前的依赖闭包预约（[`Reservation`](../src/kernel/lifecycle.rs#L488-L540)）**：停止实例时，先检查 `state.consumers(id)` 拒绝隐式级联停止（`Error::HasConsumers`）；随后在不持有任何 `GuestSlot` 的前提下，BFS 遍历目标实例的声明依赖闭包，将闭包内所有实例标记 `entry.reservation = Some(token)`，调用 `shared.wait_idle(&slots)` 等所有在途调用排空后，才获取目标实例的 `GuestSlot` 并传入 `context.teardown = Some(reservation.token)` 执行 `Invocation::Stop`。
- **为什么要这样做（解决什么实质问题）**：
  - **为什么必须有 `Phase::Ready` + `batch` 号**：同批次按依赖顺序先启动 `provider`、再启动 `consumer` 时，`consumer` 在自己的 `init()` 中合法地需要调用刚初始化好的 `provider`。如果 `provider` 初始化完直接标为 `Running`，那么在 `consumer.init()` 还没跑完前，外部宿主就能向 `provider` 提交业务请求；一旦 `consumer.init()` 失败触发本批回滚，`provider` 就已经对外部泄露了无法撤回的状态。[`Shared::admission`](../src/kernel/calls.rs#L251-L253) 通过 `entry.phase == Phase::Ready && context.batch == Some(entry.batch)`，精确做到了“对同批后续实例的 `init` 可见，对批次外部完全不可见”。
  - **为什么停止必须先做 `Reservation` 排空**：因为嵌套调用是 `try_lock` 遇忙即报 `Error::Busy` 的。当实例 X 执行 `guest.stop()` 清理资源时，它可能需要调用所依赖的提供者 Y。如果不先给 Y 挂上 `reservation` 拦住外部新 root 请求（[`run_queue`](../src/kernel/calls.rs#L358-L365) 见到 `reservation.is_some()` 会暂停取新请求）并等待在途请求排空，X 在 `stop()` 中调用 Y 时一旦撞上外部并发请求就会拿到 `Error::Busy` 导致清理失败。同时，[`admission`](../src/kernel/calls.rs#L260-L268) 专门放行了 `continuing`（即挂上 `reservation` 时已经 `in_flight` 的调用链继续调用其下游依赖），防止 `wait_idle` 等待一个被 `reservation` 自己卡住的在途调用。
- **必要性评估**：**非常有必要**。`Ready + batch` 与 `Reservation + continuing` 是整个生命周期管理含金量最高的部分，严丝合缝地闭合了 `init` 和 `stop` 阶段调用依赖的并发竞态。近期补齐的 `ActivationSite` 与 `CleanupFailure` 结构化归因也很必要，解决了回滚报错覆盖启动首因的问题。

---

### 3. 固定 WIT 字节边界、逐次命令级复核与 SDK 宏的依赖声明断层
- **源码定位**：[`wit/plugin.wit`](../wit/plugin.wit)、[`src/component.rs`](../src/component.rs#L165-L230)、[`src/kernel/calls.rs`](../src/kernel/calls.rs#L215-L236)、[`sdk/macros/src/plugin.rs`](../sdk/macros/src/plugin.rs#L380-L390)
- **代码是怎么做的 & 为什么要这样做**：
  - **为什么不用业务 WIT 而固定唯一的 `wit/plugin.wit`**：Wasmtime 的 `component::bindgen!` 在宿主编译期生成 Rust 类型。如果把业务接口写进 WIT，宿主每接入一种新业务能力就必须改宿主源码并重新编译宿主二进制。将 WIT 固定为通用的 `resolve(alias) -> capability` 与 `call(capability, method, payload)` 字节传输层，把业务契约留在 Guest 侧的 `#[kernel_sdk::interface]` trait 或 `generate_guest_client` 生成代码中，才能实现“宿主不随业务扩展重新编译”。
  - **为什么 Guest 在 `init` 时已经拿到了 WIT `Resource<CapabilityLease>`，每次调用 [`HostCapability::call`](../src/component.rs#L189-L220) 时还要重新执行 `shared.resolve(self.owner, &self.scope, &alias)`**：
    1. 校验目标提供者实例是否仍然存活且未换代（`resolved.as_ref() == Some(&expected)`），防止 Guest 拿着缓存的资源句柄调用已停止或已撤权的提供者；
    2. 按当前进入的方法作用域 `InvocationScope::Call { capability, method }` 检查 [`Manifest::command`](../src/manifest/mod.rs#L119-L131) 的 `dependencies` 白名单，防止插件在 `init()` 阶段拿到句柄后，在未声明该依赖的方法中越权调用。
- **评估发现的实质断层（需关注）**：
  - 内核在 `Manifest` 和 `Shared::resolve` 中实现了精细到**每个导出命令（per-command）**的依赖白名单检查；
  - 然而在作者侧过程宏 [`sdk/macros/src/plugin.rs:380-390`](../sdk/macros/src/plugin.rs#L380-L390) 中，生成每个导出方法的 `[provides.<cap>.commands.<method>]` 时，代码直接遍历了 `#[provider]` 结构体上的**全部 `requires` 字段**写入 `dependencies = [...]`。
  - **实质影响**：任何使用 `#[kernel_sdk::plugin]` 编写的插件，其所有导出方法在生成清单里都自动拥有该插件的全部依赖；内核在每次 `HostCapability::call` 时执行的 `command.dependencies.iter().any(...)` 检查，对 SDK 插件而言实际上退化成了“实例级依赖检查”，只有手写 `Manifest` + 低层 `register_plugin!` 的测试夹具才能触发命令级隔离。

---

### 4. 三阶段按需加载（`PluginCollection` → `assemble` → `prepare_activation`）与拓扑排序
- **源码定位**：[`src/package/collection.rs`](../src/package/collection.rs)、[`src/assembly/mod.rs`](../src/assembly/mod.rs)、[`src/assembly/graph.rs`](../src/assembly/graph.rs)、[`src/assembly/activation.rs`](../src/assembly/activation.rs)、[`src/package/registry.rs`](../src/package/registry.rs)
- **代码是怎么做的 & 为什么要这样做**：
  - Wasmtime `Component::new` 同步编译一个 ~33.5 KiB 组件在 release 下耗时 **~40 ms**，而纯内存清单依赖规划耗时仅 **~15 µs**。若不把“清单发现/规划”与“组件读取/编译”拆开，当候选集有几十个插件而本次只启动其中两三个时，预编译全部候选会造成秒级冷启动停顿并耗尽 `max_artifacts`。
  - 因此代码拆分为：
    1. `PluginCollection::read` 只读取 `plugins.toml` 拿到未编译的 `PackageRef` 快照（含 `Manifest` 与预期 SHA-256）；
    2. `Kernel::assemble` 在纯内存中从 `roots` 做 BFS 依赖展开，生成 `AssemblyPlan`（不读 `.wasm`、不编译、不分配 `InstanceId`）；
    3. `Kernel::prepare_activation` 仅对 `plan.starts` 选中的包读取 `plugin.wasm`，校验 SHA-256 及内嵌 `kernel.plugin.manifest.v1` custom section，若同一 `(id, version, sha256)` 已注册且已验证则直接复用现有 `ArtifactId`，否则才编译。
  - **为什么在 `assemble` → `prepare_activation` → `activate` 链路中会调用 4 次 [`validate_manifest_graph`](../src/assembly/graph.rs#L15-L97)**：因为 `AssemblyPlan` 是无锁冻结计划而非资源预约（B04）。宿主可能在 `assemble` 后、`prepare_activation` 前，或在 `prepare_activation` 入队后、`drive()` 真正拿到 `lifecycle` 锁前，停止了被复用的 `Existing` 实例或启动了同名实例。因此在每个状态边界重跑一次微秒级的纯图校验，是守住“计划失效即拒绝启动”的必要代价。
- **必要性评估**：
  - **三阶段分离与制品按需编译/复用非常必要**；最近提交的 B01（[`AssemblyError::UndeclaredBinding` / `IncompatibleBinding`](../src/assembly/mod.rs#L201-L218)）也很必要，补齐了多消费者场景下显式绑定配置错误的消费者与目标定位。
  - **工作区中未提交的 [`src/assembly/graph.rs`](../src/assembly/graph.rs#L33-L95) 改动评估（已与 Codex 达成共识）**：
    - 原实现用 `dependencies: Vec<BTreeSet<usize>>` + `remaining: BTreeSet<usize>` 每轮从剩余节点重找第一个就绪节点（逆序依赖链下每轮重复扫描未就绪节点，$O(V^2 \log V)$ 且每节点一次集合分配）；
    - 现改为基于入度计数 `pending: Vec<usize>` + 反向邻接表 `consumers: Vec<Vec<usize>>` + `ready: BTreeSet<usize>` 的 Kahn 算法（$O(V \log V + E)$，其中 $E$ 按绑定别名计数）。由于默认实例上限为 64（[`src/limits/mod.rs:35`](../src/limits/mod.rs#L35)），该改动作为减少 [`assemble`](../src/assembly/mod.rs#L545) 与持锁激活规划 [`plan()`](../src/kernel/lifecycle.rs#L365) 重复扫描的内部整理保留，不宣称可感知的冷启动提速。
    - **三项等价性不变量**：
      1. 同一消费者的多个 alias 指向同一本批 provider 时，`pending[index]` 计数与 `consumers[provider]` 反向边一一对应；
      2. 每一步 `ready.pop_first()` 仍取当前所有就绪节点中输入下标最小的一个（包括刚被前序节点解锁、但输入下标比原先已在 `ready` 中的独立节点更小的消费者）；
      3. 存在环时，`Error::Cycle` 仍按输入顺序列出所有 `pending[*i] != 0` 的未出队节点（包含被环阻塞的下游节点，排除已正常出队的独立节点）。

---

### 5. 单一事实来源的包构建（`PluginPackager`）
- **源码定位**：[`sdk/macros/src/plugin.rs`](../sdk/macros/src/plugin.rs#L503-L508)、[`src/manifest/artifact.rs`](../src/manifest/artifact.rs#L16-L43)、[`src/package/build.rs`](../src/package/build.rs#L119-L171)
- **代码是怎么做的 & 为什么要这样做**：
  - `#[kernel_sdk::plugin]` 在编译 guest 时直接把 TOML 清单字节放进 Wasm 的 `kernel.plugin.manifest.v1` link section；
  - `PluginPackager::package` 用 `wasmparser` 从 core module 提取该 custom section 解析校验 `Manifest`，再用 `wit_component::ComponentEncoder` 编码为 Component，复核编码后 Component 内嵌的 `Manifest` 未变，最后写出 `plugin.wasm` 与 `plugin.toml`。
- **必要性评估**：**非常必要**。它保证了插件声明与二进制永远同源（插件作者不需要手写维护第二份 `plugin.toml`），且宿主/作者无需在机器上额外安装外部 `wasm-tools` 或 `cargo-component` CLI。

---

## 二、已实现但明显偏重 / 过度设计的部分（守住边界，不再加码）

以下模块虽然已经实现并有测试覆盖，但从核心宿主库的职责与投入产出比来看**明显偏重**。原则是：**保持现有已通过的契约稳定，绝不在这些方向上继续叠加新功能**：

1. **独立的编译期策略过程宏 crate（[`policy-macros/`](../policy-macros/src/lib.rs)）**：
   - `BehaviorPolicy` 仅有 4 个授权开关，宿主本身就是 Rust 代码，直接写 3 行链式 `.allow_*()` 调用远比维护外部 `host-policy.toml` + 一个 158 行的 proc-macro crate 简单直接。
2. **`ProviderChoice` 的 SHA-256 持久化指纹协议（[`src/assembly/choice.rs`](../src/assembly/choice.rs)）**：
   - 遇到多候选歧义时不瞎选第一个、报错返回 `AmbiguousProviders` 是必要的；但为“交互式选择并跨进程持久化缓存”专门设计一套带 `ostler-provider-choice-v1` 二进制长度帧的 SHA-256 `ChoiceKey` 属于超前设计——绝大多数宿主遇到歧义只需在配置里加一行显式 `bindings = { ... }`。因此 **B10（半成功计划 / 同时聚合歧义与缺失依赖错误）坚决不做**。
3. **三层限额结构（`Limits` / `LimitOverrides` / `LimitAllowance`）与非递归目录白名单（[`src/limits/overrides.rs`](../src/limits/overrides.rs)、[`src/policy.rs`](../src/policy.rs)）**：
   - `BehaviorPolicy` 的目录白名单只是路径字符串精确匹配（不是 OS 沙箱，且父目录授权不能覆盖子包目录，导致实际使用几乎只能开 `allow_package_loading()`）；`LimitAllowance` 区分“未传值”与“传了等于默认值的显式值并报错 `LimitNotAllowed`”也过于琐碎。现有的 6 个可覆盖字段已足够，**不再把其余 8 个 `Limits` 字段继续搬进 `LimitOverrides` / `LimitAllowance`**。
4. **双通道观测并存（[`src/profiler.rs`](../src/profiler.rs) 426 行 + [`src/observation.rs`](../src/observation.rs) 498 行）**：
   - `observation.rs` 的 `ObservedFuture` 跨 poll/drop 恢复 subscriber 上下文以及锁外触发回调非常严谨；但在此之上又在核心库内维护一套独立的 426 行有界内存记录器 `Profiler`（而非由外围 `tracing_subscriber::Layer` 消费），使观测代码占了核心库近 1/4 体量。**`Profiler` 保持现状冻结，绝不扩展普通高频调用采样、增量游标或在线开关**。
5. **跨平台严格 No-Replace 发布系统调用封装（[`src/package/publish.rs`](../src/package/publish.rs) 450 行）**：
   - 同父目录 `tempfile` 暂存两文件后整体目录改名以防止半更新包是必要的；但为了防并发进程同时抢占同一个全新输出目录而封装 Linux `renameat2(NOREPLACE)` / macOS `RENAME_EXCL` / Windows `MoveFileExW` + Verbatim UNC 路径转换则偏重。好在它已被 `packaging` feature 隔离，默认宿主不编译它，保持现状即可。

---

## 三、当前未收尾项与后续库代码裁决（已验收通过并收口）

### 1. 已完成并按独立意图拆分提交的库代码收尾（总指挥复核通过）

按 [`AGENTS.md`](../AGENTS.md#L3-L11) 的“选手与裁判分离”原则，**`tests/` 下的验收与回归测试已由总指挥直接落盘就位**，Codex 无需再修改 `tests/`，只需处理 `src/` 下的实现与 Clippy 修正并通过全量门禁后提交：

1. **已由总指挥落盘的 `tests/` 变更（Codex 仅负责跑通并按如下提交拆分归档，不修改测试逻辑）**
   - [`tests/client_generation.rs:159-335`](../tests/client_generation.rs#L159-L335)：总指挥已将 `Project::package` 改为显式接收 `output_name`，为三次 provider 打包分别指定独立输出目录（`provider-v1-package`、`provider-v1-2-4-package`、`provider-api-4-5-7-package`），保留同一 Cargo 客户项目与 `self.build` 缓存。
   - [`tests/assembly.rs:216-238, 918-943`](../tests/assembly.rs#L216-L238)：已审定保留 `newly_ready_consumer_precedes_later_independent_candidate` 与 `cycle_reports_blocked_nodes_in_candidate_order` 两个回归测试。

2. **由 Codex 负责修改的 `src/` 实现代码与提交拆分**
   - **提交一（测试修正归档）**：直接提交总指挥已改好的 [`tests/client_generation.rs`](../tests/client_generation.rs)。
   - **提交二（`src/` Clippy 门禁清理）**：由 Codex 修改 [`src/kernel/tests.rs:470`](../src/kernel/tests.rs#L470)、[`src/assembly/mod.rs:378`](../src/assembly/mod.rs#L378)、[`src/client_generation.rs:110-124`](../src/client_generation.rs#L110-L124)、[`src/package/collection.rs:361`](../src/package/collection.rs#L361) 四处 Rust 1.100.0 Clippy 告警，确保不改变拒绝启动候选归因、标识符拼写检查与非法摘要错误语义。
   - **提交三（拓扑排序实现与验收测试）**：将 [`src/assembly/graph.rs`](../src/assembly/graph.rs) 的 Kahn 入度计数实现与 [`tests/assembly.rs`](../tests/assembly.rs) 的两个回归测试一并提交。

- **验收结果**：Rust 1.100.0 下，使用 `scripts/cargo-safe` 串行执行 workspace `check`、`clippy --all-targets -- -D warnings` 和全量 `test`，均开启 `--all-features --locked`。三项通过，测试共 255 项通过、0 项失败，1 项手动性能实验按原标记跳过。先前失败的生成客户端用例及两个装配回归用例均通过。
- **提交结果**：`355672e` 归档生成客户端测试的独立输出目录，`d0ea9f4` 清理库内 Clippy 告警，`b3d012a` 提交入度排序和两项装配回归。提交范围已逐笔核对。

### 2. 明确暂缓 / 不启动的事项（达成共识）
- **SDK 宏的命令级依赖收窄语法（暂缓）**：[`sdk/macros/src/plugin.rs:380-390`](../sdk/macros/src/plugin.rs#L380-L390) 当前为每个导出方法填入 `cfg` 下启用的全部 `#[require]` 字段，而内核 [`Shared::resolve`](../src/kernel/calls.rs#L215-L236) 与 [`tests/command_dependencies.rs:189`](../tests/command_dependencies.rs#L189) 已完整支持并验证了命令级授权与缓存句柄复核。在出现真实插件需要于同一结构体中区分方法权限（如 `preview` 禁调 `writer`、仅 `publish` 可调 `writer`）且手写清单不足以覆盖前，**保留现有宏语义与内核逐次权限复核，不扩充 SDK 宏语法**。
- **#4 冷启动优化 / B12 拆分编译与登记（暂不启动）**：[上一轮 release 实测](2026-11-21-architecture-review.md#51-实测结果运行中加载-b-对已有调用-a-的延迟影响)已证实 33.5 KiB 组件首次 `install` 约 40 ms、同 Kernel 复用仅 0.11 ms。无具体宿主帧预算（如 <16.6 ms 热加载）约束前，不拆分 `Kernel::install` API，不引入磁盘原生编译缓存。
- **#8 编译阶段资源硬隔离 / #11 载荷 Schema / B13 宿主回调注入 / #12–#15（不启动）**：无不可信第三方插件沙箱或真实动态回调需求前均不启动。
