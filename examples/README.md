# 库使用示例

这里的宿主是库的消费者，不接管你的应用主循环。两个插件分别编译为独立 Wasm 组件，宿主只用 `ostler` 公共 API，插件只用 `kernel-sdk`。

- `minimal`：保留低层单组件安装、激活、调用、停止的入门链路。
- `interaction`：用编译期宿主策略授权行为，再读取运行时配置和目录插件包；源码不指定插件身份、包路径、启用根、候选或绑定。调用对象与方法也从参数取得。
- `componentize`：第二层应用调用 `PluginPackager` 和 `build_collection_index` 的薄 CLI 示例；输出目录插件包及集合索引，不执行插件、不下载安装。
- `profiler`：读取相同运行配置，展示宿主持有的生命周期快照；成功或准备失败后都能查看已有记录。

正式 CLI 位于独立的 `kernel-cli` crate，使用方式见[根 README 的 CLI 章节](../README.md#cli)。这里的 examples 保留库 API 消费者定位；`componentize` 仍显式接收包目录，而正式 `kernel package` 默认直接输出当前目录的 `plugin.toml`、`plugin.wasm`，两者共享同一目录包格式。

## 从零构建并运行

在**仓库根目录**依次执行。需要 Rust 1.97 或更新版本；首次构建需要下载锁定依赖。内存受限时保持最多两个并行编译任务。

### 1. 独立编译插件

```sh
rustup target add wasm32-unknown-unknown
scripts/cargo-safe build --manifest-path examples/plugins/Cargo.toml --target wasm32-unknown-unknown --target-dir examples/plugins/target --locked
```

`plugins/` 有自己的 workspace 和锁文件，包含共享 Rust 接口库 `contracts` 和两个独立 `cdylib`，不是测试夹具的 feature 变体。SDK 将固定 WIT 元数据和生成的契约元数据一起嵌入 **core module**；它不能直接作为 component 安装。

### 2. 最小宿主

```sh
scripts/cargo-safe run --features packaging --locked --example componentize -- examples/plugins/target/wasm32-unknown-unknown/debug/example_uppercase.wasm target/example-packages/formatter
scripts/cargo-safe run --locked --example minimal
```

打包命令打印输出包目录，minimal 的 stdout 为 `HELLO`。也可以将包目录作为 minimal 的参数：

```sh
scripts/cargo-safe run --locked --example minimal -- /path/to/package
```

该低层宿主直接从包目录内的 `plugin.wasm` 读取嵌入契约，不读取源清单。阅读 [`minimal.rs`](minimal.rs)：组件 → 提取 Manifest → install → activate → 应用驱动 → submit → 再次驱动 → 显式 stop。

### 3. 准备目录插件包

每个包目录固定使用 `plugin.toml` 和 `plugin.wasm`。目录名不代表插件身份：插件 id、精确版本、提供能力、命令及本地依赖都来自静态清单。提供能力下的 `commands.<方法名>.dependencies` 引用根 `dependencies` 中定义的本地名称；一个方法可以同时引用多个依赖。

```sh
scripts/cargo-safe run --features packaging --locked --example componentize -- examples/plugins/target/wasm32-unknown-unknown/debug/example_uppercase.wasm target/example-packages/formatter
scripts/cargo-safe run --features packaging --locked --example componentize -- examples/plugins/target/wasm32-unknown-unknown/debug/example_greeter.wasm target/example-packages/welcome
```

第二个参数是包目录，不是组件文件名。`PluginPackager` 在目录内固定写入 `plugin.wasm` 和 `plugin.toml`；示例再用 `build_collection_index` 为当前包生成 `collection.toml`。两个插件没有手写 plugin.toml；元数据缺失、重复、非法或编码后丢失会在写包前报错，不回退到手写清单。集合索引记录精确清单、相对目录和最终组件 SHA-256，构建时校验外部与内嵌清单一致；生成 API 返回确定性 TOML，由宿主写盘。默认组件上限取 `Limits::default().max_component_bytes`。有效输出覆盖同名生成物，不修改其他文件；IO 失败可能留下部分输出，须完成后再登记或分发。全过程不执行插件。

### 4. 配置并运行多插件宿主

[`runtime.toml`](runtime.toml) 是可选的可信宿主输入适配，不是插件自行提供的授权，也不是内核运行操作必须接受的配置。程序化宿主可直接构造 `AssemblyRequest`，不使用这个文件格式：

```toml
collections = [
    "../target/example-packages/welcome/collection.toml",
    "../target/example-packages/formatter/collection.toml",
]
roots = ["welcome"]

[limits]
max_instances = 8
queue_capacity = 4
call_timeout_ms = 5000
max_payload_bytes = 16384
memory_bytes = 4194304
max_history = 16


[[instances]]
name = "welcome"
package = { id = "example-greeter", version = "0.1.0" }

[[instances]]
name = "formatter"
package = { id = "example-uppercase", version = "0.1.0" }
```

相对集合索引路径按**该配置文件所在目录**解析，与启动宿主的工作目录无关。索引中的包路径相对索引目录。实例名和包目录名可以独立修改；包身份按清单 id 和精确 version 匹配，不猜名字、不选最新。索引目录和选中包目录分别需要精确授权，授权父目录不递归授权子包。

```sh
scripts/cargo-safe run --locked --example interaction -- examples/runtime.toml welcome example:greeter greet Ada
```

stdout：

```text
Hello, ADA!
```

完整参数格式为：

```text
interaction <runtime.toml> <instance> <capability> <method> [UTF-8 payload]
```

没有默认插件名单，也没有旧版“仅传组件目录”的回退路径。`instance` 必须是本次启用记录中的新实例。增加其他插件时，准备其目录包、修改配置和调用参数即可，宿主源码不需新增分支或重新编译。

阅读 [`interaction.rs`](interaction.rs) 的链路：

```text
程序授予读取/包加载/依赖启动行为
  → Kernel::builder().policy(policy).config_file(path).prepare()
    （同步读取参数、登记、装配，仅提交 guest 操作）
  → 得到唯一 Kernel 和 startup Operation
  → 宿主 drive → startup.wait 得到启用回执
  → Kernel::submit / drive（直接使用同一个 Kernel，无穿透访问）
  → Kernel::stop_batch（只清理本批新实例，逆依赖顺序逐项报告）
```

示例业务调用为：宿主 greet → 生成包装注入 `Uppercase` → greeter 调用 `uppercase.convert(payload)` → Kernel 转发给 uppercase → greeter 拼接问候。greeter 不写 resolve 字符串或重复依赖声明，宿主也不执行大小写转换。

## 程序限制行为，运行配置填写参数

`interaction.rs` 通过 [`host-policy.toml`](host-policy.toml) 在编译期授予配置文件读取、显式包目录加载和额外依赖启动，不授予 Existing 复用。运行参数仍来自另一个文件 `runtime.toml`，省略使用库默认；不需要第二张同名参数许可表。

```rust
let policy = ostler::behavior_policy!("examples/host-policy.toml");
```

这个源路径相对调用包的 Cargo.toml，不相对 `interaction.rs` 或运行期 cwd。无需宿主 `build.rs`；坏策略直接导致编译失败，修改后须重编译。已构建二进制运行时不读取策略源，但 `cargo run` 会先进行构建检查。

策略只含四项：`config_read`、`dependency_start`、`existing_instances` 为布尔值，`package_loading` 可为布尔值或精确目录列表。缺省拒绝，未知字段报编译错误。目录列表的相对路径仍在 Kernel 构造时按运行期 cwd 固定，不按策略源位置解释。Rust 函数入口保留，也可在宏后调用 `allow_*` 追加授权，但不能收窄已有授权。

这个策略是宿主构建输入，不是交给运行用户自我授权的配置；运行文档仍拒绝行为授权字段。实例 ID 必须在运行期生成，因此精确授权仍用 `kernel.grant_existing(id)`。

- Builder 默认拒绝未授权行为；文件请求不能打开这些权限。示例允许所有显式包路径，不扫描、不下载，也不授予 Existing 复用。需要更窄范围时可用 `allow_package_directory(path)`。
- 文件与 `.config(RuntimeConfig)` 使用同一参数规则；后者接受宿主已有配置系统的值，不另读配置文件。
- max_instances / queue_capacity / max_payload_bytes / memory_bytes 必须为正；max_history=0 不保留终止历史，call_timeout_ms=0 立即过期，不是无限。
- 如确需另设参数调整范围，宿主才选择 `.limit_allowance(...)`；未提供时合法值直接生效。例如 max_instances=129 不再被此示例的硬编码 128 拒绝。可选策略仍是请求限制，不是全局硬资源上限。
- prepare 含同步 IO/编译，但不执行 guest；启动结果在宿主 drive 后取得。来源冲突报错，没有缺文件回退。
- 已有 Kernel 可 `configure(value)`；省略参数保留当前值，显式改变全局值要求新 Kernel，并在包 IO 前报错。没有配置自动重载。
- memory_bytes 仍按每个线性内存计，期限仍是软期限，消息检查仍有 lift 后边界。

完整字段、可选策略及低层入口见 [主 README](../README.md#程序与文件的配置职责)。本轮保留已有文档结构，不传业务参数，不改 WIT，不添加目录发现。


## 授权、绑定与失败

- `collections` 是显式索引来源，不扫描父目录或旁边目录。读取索引与清单规划不读取组件、不编译；仅准备选中包，验证最终字节的摘要和嵌入契约后编译。
- `instances` 是本次允许按需启动的候选；`roots` 指定必须启用的新实例。未选中的候选不加载也不启动，未列入的包不参与选择。无集合时仍可明确引用已 `register` 的包；多个输入索引出现相同身份会拒绝，不按顺序覆盖。
- 必需依赖只有一个合格候选才自动绑定；没有候选报缺失，多个候选报歧义，不按目录顺序猜测。
- 在消费者的 `[[instances]]` 表中加入 `bindings = { uppercase = "formatter" }` 可明确选择。绑定名就是 provider 的依赖字段名，不是提供者插件名。目标必须在本次候选或 `allow_existing` 范围内；配置不合格就失败，不回退。
- 长期宿主的 `allow_existing = ["keeper"]` 只是请求；还要程序在构造时允许复用，或在实例就绪后调用 `kernel.grant_existing(id)` 授予具体代际。授权不会传给同名新实例。复用者不属于本批 stop，本示例没有授予复用，也没有跨进程安装数据库。
- 独立 `register` 拒绝同身份重复、允许不同版本并存。索引准备只复用已验证摘要与完整清单一致的制品；不同内容的同身份报冲突。同内容的不同授权目录可复用编译结果并保留全部来源。裸字节 install 保留同身份可重复安装，不占目录身份。
- 批量登记与按需准备逐项报告，**不是原子事务**。现有 Kernel 准备失败保留成功项和复用项但不提交激活；Builder prepare 失败释放临时 Kernel，报告中的 ID 随之失效。错误包含失败路径和原因。
- 文档允许 roots 缺少/为空；prepare/configure 校验参数后直接返回完成的空回执，不读索引、不编译、不执行插件。独立 `assembly_request(kernel, collections)` 是纯转换且仍拒绝空 roots。只需预加载时显式调用 `register` 或 `load_packages`。
- 启用失败使用既有回滚，仅清理新批。成功后无论调用失败还是本地准入失败，都尝试 `stop_batch`；停止收集每项结果，不级联关闭外部消费者。持有失败的启用回执可以重试停止。
- Kernel 和回执没有隐式 guest stop。prepare/configure 返回的 Operation 可在未开始时 cancel；丢等待观察者不取消，需继续驱动 Kernel。enable/stop_batch 仍是宿主轮询时推进的便利 future，不是后台执行器。

## 不读配置文件也可以使用

只有一个运行对象，不需要先建 Kernel 再套管理器。下面是单包调用片段，`package_path` 和 `instance_name` 由应用提供：

```rust
use ostler::{AssemblyRequest, InstanceSpec, Kernel, Limits};

let mut kernel = Kernel::new(Limits::default())?;
let registered = kernel.register(package_path)?; // 只登记时到这里即可
let request = AssemblyRequest::new([instance_name])
    .allow_start(InstanceSpec::new(instance_name, registered.artifact()));
let enabled = kernel.enable(request).await?;
// kernel.capability / submit / drive ...
let stopped = kernel.stop_batch(&enabled).await;
if !stopped.is_success() {
    return Err(format!("partial stop failures: {:?}", stopped.results).into());
}
```

实例、编译制品和来源元数据都由该 Kernel 管理；AssemblyRequest 是输入，EnabledPlugins 是回执，不是新的运行时包装。


## 插件作者入口与业务约定

- [`plugins/contracts/src/lib.rs`](plugins/contracts/src/lib.rs)：`#[interface]` 标注真实 Rust trait，一次定义协议身份、精确版本和方法，生成 `UppercaseClient`、`GreetingClient`。
- [`plugins/uppercase/src/lib.rs`](plugins/uppercase/src/lib.rs)：`#[provider]` 标记结构体，平铺的 `#[export] impl Uppercase for UppercaseProvider` 按真实 Rust trait 导出能力。
- [`plugins/greeter/src/lib.rs`](plugins/greeter/src/lib.rs)：`#[require] uppercase: UppercaseClient` 是真实字段；普通 `impl Greeting for Greeter` 中直接 `self.uppercase.convert(payload)`，不再添加注入参数或套一层模块。

`#[plugin]` 的 id/version 默认使用该 crate 的 Cargo package.name/package.version，允许显式覆盖。当前包身份为 `example-greeter@0.1.0`、`example-uppercase@0.1.0`；**能力协议仍是下表的 1.0.0**。包名原样使用，不自动将连字符改成点。

依赖只在字段声明一次；字段名就是本地绑定名，例如 `uppercase`。provider 的所有导出命令都获得全部已声明依赖的允许上界，不推导方法体；不同字段可指向同种 Client 并绑定不同实例。普通字段按其类型 Default 初始化，客户端在 init 注入，provider 本身无需 Default。客户端保留到 stop，资源随实例释放，使用时仍接受当前命令授权和撤销检查。

导出是普通 trait impl，Rust 检查方法签名及完整性；多个 trait 的同名 run 通过 UFCS 区分，共享同一真实 provider。宏不改方法体、不生成私有命令 trait，也不从 trait 名猜 Client 路径。跨 crate 协议描述由 Rust 求值；不写共享文件、不运行插件。旧 state 参数、export 子模块及 provide 别名入口移除。

当前字节 profile 不变：`&[u8] -> Result<Vec<u8>, CallError>`。任意业务 codec 和 input/output 自动描述仍未实现。支持导出 impl、方法和字段直接 cfg；release/fat-LTO、增量源码/Cargo 版本变更及漏声明的真实编译失败由验收测试覆盖。低层 SDK 仍有实际消费者，刻意绕过生成路径不获得静态完整性保证。

| 能力 @ 版本 | 方法 | 输入 | 输出 |
| --- | --- | --- | --- |
| `example:uppercase@1.0.0` | `convert` | UTF-8 字节 | Unicode 大写，例如 `Straße` → `STRASSE` |
| `example:greeter@1.0.0` | `greet` | UTF-8 字节 | 委托 uppercase 后拼接 `Hello, …!` |

非法 UTF-8 返回业务错误，不用 panic 表达。未声明方法由核在进入 guest 前拒绝（宿主提交返回 `UnknownCommand`）；经固定 WIT 转发的远端未知方法仍使用通用 Fault 诊断。字节协议由插件双方约定，不加入内核或固定 WIT；ABI 和声明检查不证明业务实现履约。

这些示例使用本地可信插件，stdout 原样输出业务字节；不要把不可信插件的原始响应直接显示到交互终端。包/配置各限 64 KiB，组件沿用 Kernel 大小限制，只读取普通文件；符号链接遵循操作系统规则，不承诺两文件原子快照或文件系统沙箱。IO 和编译同步，guest fuel 不限制编译开销。

## 生命周期观测宿主

按上面的步骤构建两个插件并准备目录包，然后运行：

```sh
scripts/cargo-safe run --locked --example profiler -- examples/runtime.toml
```

示例通过 `.profiler(profiler.clone())` 显式启用；驱动并停止本批后，由宿主读取 `snapshot()`，打印阶段、关联关系、历时和结果。原始结构化记录可直接交给应用自己的 UI，不需要解析示例输出。失败时也先展示记录，再返回错误。

默认最多保留 64 条活动记录和最近 256 条完成记录；检查 dropped/evicted 后再解释报告。全部时间为历时：异步阶段包含宿主暂停推进、让出及嵌套调用；不能把父子阶段相加，也不能称为 CPU 时间。parent 是包含关系，cause（submitted_by）只是提交来源；prepare 返回不等于插件已就绪。Ready/Binding 是标记。完整边界见 [主 README](../README.md#可选的生命周期观测原型)。


## 检查

```sh
scripts/cargo-safe test --features packaging --locked --test management --test library_examples --test compiled_policy
scripts/cargo-safe test -p kernel-cli --locked --test commands
scripts/cargo-safe clippy --workspace --all-targets --all-features --locked -- -D warnings
scripts/cargo-safe fmt --all --check
cargo fmt --manifest-path examples/plugins/Cargo.toml --all --check
scripts/cargo-safe clippy --manifest-path examples/plugins/Cargo.toml --target wasm32-unknown-unknown --target-dir examples/plugins/target --workspace --all-targets --locked -- -D warnings
```

宿主和 guest 编译目标不同，根 workspace 的检查不自动覆盖独立 guest workspace。
