# kernel

一个可嵌入应用的 Rust / WebAssembly 插件宿主库原型。插件独立编译，宿主在运行时接收并启用组件，不为新业务能力重新编译。附带的 CLI 和 examples 是库的消费者，不接管你的应用主循环。

作者接口是 Rust trait；动态边界是 WIT / Component Model，不传 Rust vtable，也不使用跨制品 `TypeId`。业务能力名、精确版本和字节协议由插件双方约定，宿主不包含 echo、搜索、UI 等业务分支。

## 第一版范围

已实现的代码路径包括组件注册、声明驱动的运行时装配、显式绑定、依赖检查、批次初始化、调用队列、嵌套准入、停止和基本限额；验证结果以 `records/pi/reports/` 中的报告为准。

- 每实例一个 Store；WIT capability resource 只代理当前实例已绑定的依赖。
- 不提供 WASI、文件、网络、进程或任意宿主回调。
- 不实现插件市场、签名归档、事件、hook、通用后台任务、在线撤权、状态迁移或无停顿升级。
- 安装入口接收清单和 **Wasm component 字节**，不是不可信的原生编译缓存。
- 这是内存内原型，不是完整的不可信插件分发或操作系统资源隔离方案。

## 代码归属

```text
src/
  lib.rs                 公共入口和概念说明
  manifest.rs            业务声明、配置及精确契约
  assembly.rs            授权候选选择、依赖展开及无副作用装配计划
  kernel.rs              实例状态、准入、FIFO 队列、宿主驱动
  kernel/lifecycle.rs    依赖计划、批次提交、失败收尾及停止
  runtime.rs             Wasmtime、Store、生成绑定及宿主 imports
  operation.rs           操作观察者、结果及排队取消
  error.rs               调用方可区分的错误
  main.rs                附带的单组件 CLI，不是库的必需入口
wit/plugin.wit           唯一的固定动态交换协议
sdk/                     独立 guest 的 Rust 作者接口
examples/                可运行宿主、组件打包入口和独立 SDK 插件
tests/                   子代理编写的集成测试与真实 guest 夹具
```

核心先保持一个宿主 crate；SDK 单独成包是因为它面向独立 guest 编译。模块边界不自动成为公共 API，Wasmtime 生成类型也不从宿主包入口发布。

## 构建

要求 Rust 1.97 或更新版本。锁文件固定依赖解析结果；Wasmtime 为 50.0.1，guest 绑定为 wit-bindgen 0.63.0。

```sh
rustup target add wasm32-unknown-unknown
cargo check --workspace --locked -j2
cargo test --workspace --locked -j2
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -j2 -- -D warnings
cargo doc --workspace --no-deps --locked -j2
```

测试会独立构建 Rust guest，然后使用 `wit-component` 包装为真实组件。无需安装 `cargo-component` 或 `wasm-tools`；第一次需要下载依赖。受限内存环境建议最多两个并行编译任务。

## 可运行示例

库的正式示例放在 [`examples/`](examples/README.md)，不依赖测试夹具。先在仓库根目录运行最小链路：

```sh
cargo build --manifest-path examples/plugins/Cargo.toml --target wasm32-unknown-unknown --target-dir examples/plugins/target --locked -j2
cargo run --locked -j2 --example componentize -- examples/plugins/target/wasm32-unknown-unknown/debug/example_uppercase.wasm target/example-plugins/uppercase.component.wasm
cargo run --locked -j2 --example minimal
```

预期 stdout 为 `HELLO`。

| 示例 | 学习内容 |
| --- | --- |
| [`minimal`](examples/minimal.rs) | 单个真实插件的安装、激活、驱动、调用、停止 |
| [`interaction`](examples/interaction.rs) | 依据独立清单自动装配、互调及按计划逆序停止，不手写 bind |
| [`componentize`](examples/componentize.rs) | 用已有编码器将 SDK core Wasm 包装为组件 |
| [`plugins/`](examples/plugins/) | 可独立编译的 uppercase、greeter 两个 SDK 插件及清单 |

互调示例需要再打包 greeter；完整命令、业务字节约定和默认目录见 [`examples/README.md`](examples/README.md)。

## 嵌入宿主

使用顺序是：

1. `Kernel::new(Limits)` 创建宿主。
2. `install(manifest, component_bytes)` 校验声明、ABI 和 imports，并编译组件；不执行插件。
3. `assemble(AssemblyRequest)` 按授权候选生成完整绑定计划，再 `activate(plan.into_specs())` 入队；也可直接 `activate(Vec<InstanceSpec>)` 显式指定全部绑定。
4. 应用驱动 `kernel.drive().await` 或在自己的主循环中调用 `kernel.poll(cx)`，再读取操作的 `wait().await` 结果。
5. `capability(id, name)` 获取宿主调用句柄，`submit(handle, method, bytes)` 入队普通请求，同样由宿主驱动执行。
6. 显式停止消费者，再停止提供者。`stop` 不隐式级联。

`Operation` 是观察者，不是工作本身。丢弃观察者或暂停 `drive` 不会丢弃已经入队的工作；之后可以继续驱动。不能在唯一推进线程上只阻塞等待 `Operation` 而不驱动 Kernel。Kernel 本身被丢弃则是非优雅终止，不会代替显式调用 guest stop。

### 运行时装配

启用根、候选实例及允许复用的 ID 都可以来自运行时输入；宿主无需在源码中预先知道两个插件之间的依赖边。以下是库调用片段，`allowed_new_instances` 是宿主允许启动的 `InstanceSpec` 集合，不是所有已安装制品的隐式授权：

```rust
use kernel::AssemblyRequest;

let mut request = AssemblyRequest::new([requested_root]);
for spec in allowed_new_instances {
    request = request.allow_start(spec);
}
for id in allowed_running_providers {
    request = request.allow_existing(id);
}
let plan = kernel.assemble(request)?;
// 可先检查 plan.starts()、reused()、initialization_order()，再决定执行。
let activation = kernel.activate(plan.into_specs())?;
kernel.drive().await;
let ids = activation.wait().await?;
```

- 选择只来自本次 allowlist；安装不等于授权。`allow_start` 的候选只有被根或依赖选中才启动，`allow_existing` 只复用 Running 实例。此授权是可信宿主的装配策略，不是 OS 沙箱或全局动态撤权系统。
- 必需依赖按能力名及精确版本选择：唯一候选自动绑定；缺失返回 `AssemblyError::MissingProvider`；多个候选返回含名称和目标的 `AmbiguousProvider`。自动选择排除实例自身。
- `InstanceSpec::bind` 仍可显式覆盖；目标必须在同一请求授权范围内，配置无效直接报错，不偷偷选另一个。未显式绑定的可选依赖保持缺席，不自动拉起其他插件。
- `assemble` 不执行 guest、不创建实例或预约名字。所有候选身份与覆盖声明需有效；只有被选中的新实例会继续展开依赖、检查环及数量。
- `starts()` 保持入选候选的 `allow_start` 插入顺序，`activate` 返回 ID 同序；`initialization_order()` 是依赖先行顺序。消费计划前按需保存名称映射和清理顺序；停止仍用原 `stop`，共享旧提供者不属于本批清理对象。
- 计划已确定的绑定不会因后来安装插件而重选；执行前仍校验实时状态，提供者已停止、名字占用或额度不足会失败。它不是一次保证成功的资源预约。
- `artifact_manifest(id)`、`instance_manifest(id)` 返回权威清单的拥有副本；修改副本不修改内核。Ended 实例清单仅在其历史尚保留时可查，查到不表示可用。

内核不负责自动下载、扫描目录或实时改绑；完整配置选项另行设计。
### 异步基础设施

内核使用 smol 生态的独立子库 `async-lock`、`event-listener` 和 `futures-lite`：异步锁管理执行槽，通知等待处理忙槽和停止预约，`yield_now` 只用于每条 root 完成后的主动让出。条件等待采用先监听再检查状态，槽解锁、预约释放和排队取消都会唤醒等待者，不靠反复自唤醒检查条件。

这些子库不要求使用 smol 执行器，也不改变应用驱动 `poll`／`drive` 的方式。现有 `futures` 通道和工作集合继续复用。`install` 仍同步编译，不会因内部使用异步锁而变成非阻塞操作；需要隔离编译时，应由宿主安排阻塞／CPU 执行资源。

短时元数据访问仍用 `std::sync::Mutex`，临界区不跨 `await`；不为形式统一把所有锁都改成异步锁。

### 清单示例

```toml
id = "example.echo"
version = "1.0.0"

[[provides]]
name = "example:echo"
version = "1.0.0"
```

消费者在 `requires` 中声明别名、能力和版本，启用配置再把别名绑定到一个具体实例。版本只做精确匹配；未绑定可选依赖允许缺席，绑定到已结束实例则失败，不静默降级。不声明的能力不能通过探测全局目录临时取得。

### CLI

单组件且无依赖的插件可以直接调用：

```sh
cargo run --locked -- manifest.toml plugin.component.wasm example:echo echo hello
```

CLI 的第五个参数使用 UTF-8 字节作为载荷，返回字节写到 stdout。多插件绑定使用库 API。CLI 只负责读取有大小上限的文件、驱动生命周期和错误退出，不承担插件发现。

stderr 诊断转义控制字符；stdout 为保持业务字节协议不做终端过滤。不要把不可信插件的原始输出直接显示到交互终端。

## 编写插件

独立 guest crate 依赖 `kernel-sdk`，实现 `Plugin: Default` 的 `init`、`call`、`stop`，并使用 `register_plugin!(Type)` 导出固定 WIT 世界。业务预期错误使用 `CallError::Application`，不要用 panic 表达普通失败。

trait 保持同步 guest 调用语义，宿主 imports 可通过 Wasmtime 异步执行栈让出给应用驱动；本版同实例仍串行，不把这一策略描述成 Wasmtime 的普遍并发限制。

通过 `Client::resolve(alias)` 获取已声明的依赖，`Client::call(method, payload)` 发起调用。SDK 内可以再包装自己的类型化业务 trait；内核无需认识该业务类型。

本 profile 的 guest 编译目标是 `wasm32-unknown-unknown`。wit-bindgen 将组件元数据嵌入 core module，随后由 `wit-component::ComponentEncoder` 包装成 Component。不能直接把未包装的 core module 当作 component 安装。

## 必须理解的行为

### 启动和发布

先检查缺少绑定、精确版本、重复名字和环，再按依赖顺序初始化。已成功实例先批内 Ready，全部成功后一次提交为 Running；返回 ID 按输入顺序排列。失败逆序收尾本批，不停止原先共享的提供者，也不回滚已经发生的业务副作用。

资源域先于实例化存在，因为 core start 也可能执行 imports。提交前再次检查提供者仍然可用，不能把已经故障的实例重新标成 Running。

### 执行和背压

- 外部 root 按实例 FIFO 排队，队列容量不计当前执行项。
- 嵌套调用不排队：他链占用／清理预约返回 Busy；同链回到原实例返回 Reentrant。
- 当前声明图必须是 DAG，且不支持反向回调转移，所以一般循环调用在启用时就会更早被 Cycle 拒绝。Reentrant 检查是纵深防御，不代表本版已具备合法的反向调用通道。
- fuel 限制每次进入 guest 的指令预算，并周期性让出宿主；最大嵌套深度和作用域累计委托次数额外限制调用放大，后者不会随每次进入提供者重置。
- `call_timeout` 是从 root 提交开始的 **软截止时间**：排队、嵌套和完成边界检查；不是墙钟抢占，也不能撤回已生效副作用。
- `cancel` 只撤销未执行的操作。AlreadyStarted 明确表示继续执行，不能理解为已硬取消。

### 停止和故障

停止先拒绝新工作、撤销排队项，并等待正在运行的调用排空。清理前临时预约声明依赖闭包：不持执行槽等待其他忙实例，原提供者保留供 cleanup 使用，预约结束后恢复其正常准入。

本版没有脱离 Store 的任务或外部 IO 资源。因此 guest stop 返回业务错误后仍能销毁 Store 并释放资源，但终态必须是 Faulted，不能报告 Clean。Wasm trap / fuel 耗尽直接隔离该实例，不继续调用损坏 guest 的 stop；提供者不因此被连带关闭。

对 Ended 实例重复 stop 的成功只表示它已结束，不会抹除原来的 Faulted 诊断。

旧句柄绑定原 ID，不会跟随同名新实例。Ended 诊断按 `max_history` 有界保留；超出历史预算后 `snapshot` 可以返回 UnknownInstance，旧能力仍然不会复活。

停止释放实例的 Store，不移除已经编译的制品。制品在本 Kernel 生命周期内保留，尚无制品卸载 API。

### 限额不是完整沙箱承诺

实例数、制品数、组件大小、每实例 root 队列、消息、方法名、资源句柄、fuel、嵌套深度和累计委托次数都有界。`memory_bytes` 限制每块线性内存，适配器最多允许每 Store 16 块，不是整个 Store 的总内存上限。总成本仍受各项乘积影响；清单输入大小以及 activate／stop 管理命令的入口节流由宿主应用负责。

组件编译是同步宿主工作，guest fuel 不约束编译期 CPU／内存；生成绑定的 lift 也可能先分配再进行业务长度检查。本版不承诺编译洪峰保护、完整宿主分配硬上限、强实时 deadline、任意宿主 panic／OOM 恢复或操作系统级进程隔离。

## 设计与实现记录

- `records/pi/discussions/2026-10-30-wasm-plugin-kernel.md`
- `records/pi/reports/2026-10-30-wasm-plugin-kernel-report.md`
- `records/pi/discussions/2026-10-31-smol-async.md`
- `records/pi/reports/2026-10-31-smol-async-report.md`
- `records/pi/discussions/2026-10-31-runtime-assembly.md`
- `records/pi/reports/2026-10-31-runtime-assembly-report.md`
