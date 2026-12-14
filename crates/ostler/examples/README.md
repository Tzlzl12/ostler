# 库使用示例

## Astra 单文件组件

[componentize](../../build/examples/componentize.rs) 读取 SDK core module，将完整组件发布到新路径。目标已存在时保留原文件。包含清理失败的已发布结果与结果未知都需要核实现场，不能据此删除目标。示例需要可信且稳定的目录、支持硬链接的文件系统和 wasm32-unknown-unknown 编译目标。发布不承诺断电持久化。

[assemble_files](assemble_files.rs) 把第一个路径作为根，后续路径作为宿主允许检查的候选。所有文件共用一个读取预算。规划后逐个重读选中来源，在同一份缓冲区上核对完整身份并编译。示例打印最终内容摘要和绑定，止于宿主审批前，不运行插件。

从仓库根目录使用已有 SDK 测试插件运行。每次创建新目录，避免覆盖上次输出。

```sh
scripts/cargo-safe build --manifest-path crates/ostler/tests/astra_sdk/Cargo.toml --locked --workspace --target wasm32-unknown-unknown --target-dir target/astra-guest --release
out=$(mktemp -d target/astra-files.XXXXXXXX)
core=target/astra-guest/wasm32-unknown-unknown/release
scripts/cargo-safe run --locked -p ostler-build --features files --example componentize -- "$core/astra_provider.wasm" "$out/provider.wasm"
scripts/cargo-safe run --locked -p ostler-build --features files --example componentize -- "$core/astra_consumer.wasm" "$out/consumer.wasm"
scripts/cargo-safe run --locked -p ostler --features assembly --example assemble_files -- "$out/consumer.wasm" "$out/provider.wasm"
```

预期根成员 source-0 的 ro 和 rw 均指向 source-1，可选的 opt 保持未绑定。读取单个文件默认上限 4 MiB，额外保留一个探测字节。发现与重读共享 128 MiB 累计额度，余额耗尽时无法继续确认 EOF。

## 旧 Kernel 示例

先运行宿主，再沿源码看各阶段。宿主只消费 `ostler` 公共 API；插件只依赖 `kernel-sdk`。正常运行使用仓库交付的预构建包，**不需要先编译插件、安装 Wasm target 或启用 `packaging`**。

后续库能力的变化优先在可运行示例中说明：解决什么问题、输入是什么、经过哪些阶段、失败后如何清理。示例是阅读库设计的入口，不要求读者先通读测试或内部实现；插件交付物只在插件源码或 SDK 契约变化时显式重新生成。

独立使用场景的新公开能力或重要行为契约优先新增聚焦 example；同一场景增加步骤时更新现有示例，纯内部优化和普通修复不机械新增文件。源码应直接展示 API 调用顺序、输入、结果、典型错误和清理责任，不把主流程藏进辅助层。

- [`plugins/`](plugins/)：独立 guest workspace，保存共享接口和两个插件的 Rust 源码。
- [`packages/`](packages/)：预构建交付物；`uppercase/`、`greeter/` 各含 `plugin.wasm` 和生成的 `plugin.toml`，共同索引为 `plugins.toml`。组件和索引随仓库交付，不是运行时缓存。
- [`runtime.toml`](runtime.toml)：实例选择和参数，引用 `packages/plugins.toml`。

## 直接运行

在仓库根目录执行，需要 Rust 1.97 或更新版本。下面构建的是**宿主**，不编译插件；首次运行仍需下载宿主依赖。`scripts/cargo-safe` 是仓库的受限内存入口，环境要求见[根 README](../../../README.md#wsl受限内存环境)。

```sh
scripts/cargo-safe run --locked --example minimal
# stdout: HELLO

scripts/cargo-safe run --locked --example interaction
# stdout: Hello, ADA!

scripts/cargo-safe run --locked --example profiler
# stdout 为空；stderr 展示生命周期观测表。
```

`minimal` 和 `interaction` 的阶段说明、错误都写 stderr，成功停止后才把业务响应写 stdout（追加一个换行）。只看阶段可将 stdout 重定向到文件；只看业务结果可将 stderr 重定向到文件。缺失或损坏的包会真实报错，不重建、不下载、不回退到源码。

### 宿主日志与信任边界

`interaction`、`profiler` 通过私有 [`support/logging.rs`](support/logging.rs) 在参数解析成功后初始化一次宿主 subscriber；`minimal` 保持不变。默认 `RUST_LOG` 未设置或为空时明确为 `off`。例如：

```sh
RUST_LOG=ostler=debug scripts/cargo-safe run --locked --example interaction
RUST_LOG=ostler=debug scripts/cargo-safe run --locked --example profiler
RUST_LOG=off scripts/cargo-safe run --locked --example profiler
```

日志 target 统一为 `ostler`，DEBUG 阶段 span/结束事件展示 phase、outcome、elapsed_us，普通调用还展示身份、能力、方法、深度及字节数；故障有 WARN 摘要。标签限长且转义，不记录载荷或业务错误字节，不提供 guest 日志接口。日志只写 stderr、禁用 ANSI，不改变 stdout。过滤器严格解析并禁用 regex；非法过滤器、非 UTF-8 `RUST_LOG` 和初始化失败都报错，不吞失败。库本身不读环境、不安装 subscriber，也不创建隐藏线程。

subscriber 是受信任宿主代码，不是故障隔离：回调可同步阻塞或 panic，不得回驱或等待同一个 Kernel；阶段可能仍持有生命周期或 guest 执行槽租约。状态、策略与 Profiler 锁之外调用 subscriber 不代表任意重入安全。

`Profiler` 是独立的有界结构化记录通道，`snapshot()` 不依赖 subscriber。`RUST_LOG=off` 不影响 `.profiler(...)` 启用的记录；上面的第三条命令仍输出快照表。日志与快照都不是 CPU 采样，父子历时不能直接相加。


三个宿主的默认路径都从 `CARGO_MANIFEST_DIR/examples` 定位，不依赖进程工作目录。显式给出的路径仍按调用方工作目录解释；配置中的相对索引路径按配置文件所在目录解析，索引中的包路径按索引目录解析。

### 最小链路：一个组件

阅读 [`minimal.rs`](minimal.rs)：

```text
读取 packages/uppercase/plugin.wasm
  → Manifest::from_wasm：提取声明
  → Kernel::new / install：校验和编译，不执行 guest
  → activate：提交初始化
  → drive / activation.wait：宿主推进，取得实例 ID
  → capability / submit / drive / wait：调用 convert("hello")
  → stop / drive / wait：显式停止
  → stdout: HELLO
```

这个低层入口直接读取组件内嵌清单，不读外部 `plugin.toml`，也不演示集合摘要校验。它保留原有的可选包目录参数：

```sh
scripts/cargo-safe run --locked --example minimal -- crates/ostler/examples/packages/uppercase
```

### 分阶段链路：配置、集合、装配、执行

[`interaction.rs`](interaction.rs) 不把读取和装配藏在 `Builder::prepare` 里。stderr 按顺序展示以下阶段，可以对照源码逐段阅读：

1. `RuntimeConfig::read`：有界读取配置，解析相对索引路径。
2. `resolve_limits`：把显式参数与库默认值合成实际 `Limits`，再用 `Kernel::with_policy` 创建唯一运行时。纯转换不会自动应用 limits，所以这一步不能省略。
3. `PluginCollection::read`：读取索引中的声明快照，不读取子包组件、不编译。
4. `config.assembly_request`：将配置与已有集合快照纯转换为请求，不做 IO。
5. `kernel.assemble`：生成计划，展示根、选中实例、绑定、初始化顺序和实际复用项；不读组件、不执行 guest，也不预约资源。
6. `prepare_activation`：只处理选中包。首次使用某个目录会读取组件核对摘要，即使能复用已有编译制品；新制品用同一份读入字节校验内嵌声明并编译。已验证的同一目录可直接复用快照。准备完成后提交激活，返回时 guest 尚未执行。
7. `drive`，再 `startup.wait`：应用推进初始化，取得 `EnabledPlugins`。
8. `capability / submit / drive / wait`：调用业务入口。
9. `stop_batch`：按逆初始化顺序尝试停止本批全部新实例，检查每项结果，再输出响应。

`Operation` 只是观察者。只等待而不驱动 Kernel 不会执行工作；丢回执或丢 Kernel 不等于显式 guest stop。初始化失败由内核尝试批次回滚，错误包含回滚失败；没有成功的启用回执。启动成功后，即使实例查找、能力/方法准入或 guest 调用失败，宿主仍尝试停止；停止失败绝不返回成功。

无参数运行固定的成功案例；单独传 `--low-memory` 可运行相同包的启动失败案例。通用调用格式不变：

```text
interaction [--low-memory | <runtime.toml> <instance> <capability> <method> [UTF-8 payload]]
```

```sh
scripts/cargo-safe run --locked --example interaction -- crates/ostler/examples/runtime.toml welcome example:greeter greet Ada
# stdout: Hello, ADA!

scripts/cargo-safe run --locked --example interaction -- crates/ostler/examples/runtime.toml formatter example:uppercase convert hello
# stdout: HELLO
```

```sh
scripts/cargo-safe run --locked --example interaction -- --low-memory
```

此模式只把每个 guest 线性内存的上限调为 1 字节。两个包通过规划和编译；第 7 步实例化 `formatter` 时失败，不进入业务调用。宿主从 `Error::ActivationFailed` 的 `at`、`cause`、`cleanup` 输出阶段、实例名称和 ID、首因及清理失败数，无需启用 Profiler。该案例清理失败数为 0，stdout 为空，退出码为 1。

显式格式必须完整提供配置、实例、能力、方法；省略 payload 时发送空字节。参数不完整、非 UTF-8 调用参数或多余参数都报错。`instance` 必须在本次新实例回执中。默认案例以外的配置不需要在宿主新增插件分支；这个显式装配示例要求非空 roots，纯 `assembly_request` 对空 roots 报错。

## 两个插件：共享 trait 与专有普通 impl

业务链路是：宿主调用 greeter 的 `greet` → greeter 的 `UppercaseClient` 调用 `convert` → Kernel 转发给 uppercase → greeter 拼接问候。宿主不执行大小写转换，也不保存业务对象。

| 源码 | 作者入口 | 插件包身份 | 提供能力 |
| --- | --- | --- | --- |
| [`contracts/src/lib.rs`](plugins/contracts/src/lib.rs) | `#[interface]` 真实 Rust trait `Uppercase`，生成 `UppercaseClient` | 共享接口 crate，不是插件 | 定义 `example:uppercase@1.0.0` 契约 |
| [`uppercase/src/lib.rs`](plugins/uppercase/src/lib.rs) | `#[export] impl Uppercase for UppercaseProvider` | `example-uppercase@0.1.0`，使用 Cargo 默认身份 | `example:uppercase@1.0.0`，方法 `convert` |
| [`greeter/src/lib.rs`](plugins/greeter/src/lib.rs) | `#[plugin(id = "example:greeter", api_version = "1.0.0")]` 与 `#[export] impl Greeter` 的 `pub fn greet` | `example:greeter@0.1.0`，发布版本仍取 Cargo 默认 | `example:greeter@1.0.0`，方法 `greet` |

**需要多方实现或共享契约时用 trait；专有入口不必先造一个业务 trait。** uppercase 的真实 trait impl 由 Rust 检查签名和完整性；greeter 的普通 impl 只导出公开方法，能力 id 来自插件 id，协议版本来自显式 `api_version`。两条路径共用同一个 SDK、Manifest 和固定 WIT 边界，不传 Rust vtable。

greeter 仍通过 `#[require] uppercase: UppercaseClient` 声明并调用依赖，方法体直接写 `self.uppercase.convert(payload)`；没有额外的 Greeting/GreetingClient 契约。字段名 `uppercase` 同时是本地绑定名。客户端在 init 注入并保留到 stop，普通方法调用仍受当前命令的依赖授权检查。

插件发布版本 `0.1.0` 与能力协议版本 `1.0.0` 是两个概念，都精确匹配。包目录名 `greeter`、包 id `example:greeter`、实例名 `welcome`、能力 id `example:greeter` 也不是同一层身份，不能靠目录名猜测。

两个方法都使用 `&[u8] -> Result<Vec<u8>, CallError>`：`convert` 接受 UTF-8 并输出 Unicode 大写（如 `Straße` → `STRASSE`），`greet` 接受 UTF-8 并输出 `Hello, …!`。非法 UTF-8 返回业务错误，不用 panic 表达。字节协议属于插件双方，不进入内核或固定 WIT；ABI 和声明校验不能证明业务实现履约。

## 配置、授权与限额

默认 [`runtime.toml`](runtime.toml) 的关键选择是：

```toml
collections = ["packages/plugins.toml"]
roots = ["welcome"]

[[instances]]
name = "welcome"
package = { id = "example:greeter", version = "0.1.0" }

[[instances]]
name = "formatter"
package = { id = "example-uppercase", version = "0.1.0" }
```

- `collections` 是明确的索引列表，不扫描目录；索引不授予执行权限。`instances` 才是本次允许选择的新实例，只有根及选中依赖被准备、启动。
- greeter 的必需依赖只有一个合格候选，自动绑定到 formatter；缺失报错，多个候选报歧义。可在消费者表内添加 `bindings = { uppercase = "formatter" }` 显式指定，无效绑定不回退。
- [`host-policy.toml`](host-policy.toml) 是编译期可信程序输入，授予显式包加载和额外依赖启动，也为 Builder 授予配置读取；不授予 Existing 复用。显式 `RuntimeConfig::read` / `PluginCollection::read` 是宿主主动 IO，不由 Kernel 代读，行为策略不是进程文件系统沙箱。
- 运行配置填写选择和参数，不能授予行为。省略参数使用库默认；普通宿主不需要另一张参数许可表。需要额外约束时才用 `resolve_limits_with` / Builder 的 `limit_allowance`。
- max_instances、queue_capacity、max_payload_bytes、memory_bytes 必须为正；max_history=0 禁用结束历史，call_timeout_ms=0 立即过期，不是无限。memory_bytes 按每个线性内存计，不是进程内存上限；超时是软期限。
- 索引目录与选中包目录分别授权，不递归继承父目录许可。示例策略允许所有明确指定的包路径，不扫描、不下载。
- `stop_batch` 只停止本批新实例，不隐式级联，也不停止复用的外部提供者。完整配置/授权边界见[主 README](../../../README.md#程序与文件的配置职责)。

本地示例原样输出业务字节，不要把不可信插件响应直接显示到交互终端。IO 和编译同步，guest fuel 不限制编译开销；固定包布局和摘要校验也不是签名或文件系统沙箱。

## 批量装配歧义与复用选择

运行 [`assembly_choices.rs`](assembly_choices.rs)：

```sh
scripts/cargo-safe run --locked --example assembly_choices
```

内嵌一份运行 TOML：两个 greeter 根共享两个合格的 uppercase 候选，均不设 `bindings`。通过 `RuntimeConfig::parse` 和已有索引构造请求，匹配 `AssemblyError::AmbiguousProviders`，由示例宿主为两条依赖选出不同提供者。

确认计划有效后，宿主把 `ProviderChoice` 保留在内存。相同请求不再询问；只换一个消费者，另一条继续命中；增加共用候选时，两条都失效。示例只读集合索引，不读组件、不编译或执行 guest，也不写配置或选择文件。

成功计划的 `starts()` 返回 `PlannedInstance`。读取 `bindings[alias].target` 得到目标，`.reason` 得到实际选择依据。最后一步让两个消费者选中同一个 `formatter-a`：显式指定的返回 `ExplicitBinding`，自动选中唯一候选的返回 `OnlyEligible`。采用宿主答案时返回 `ProviderChoice`，不区分刚回答还是从缓存恢复。

## 复用运行中的提供者

[`existing_provider.rs`](existing_provider.rs) 用同一 Kernel 分两次启动：先启动 `formatter`，再让 `greeter` 使用这个已经运行的实例。

```sh
scripts/cargo-safe run --locked --example existing_provider
```

`grant_existing(formatter)` 授权复用这个具体的实例 ID，`allow_existing(formatter)` 把它列入这一次请求。计划只启动 `greeter`，`reused()` 列出原 `formatter` 的 ID。`greet("Ada")` 得到 `Hello, ADA!`；对本批回执调用 `stop_batch` 后，用原 ID 调用 `convert("hello")` 仍得到 `HELLO`。最后由最初启动 `formatter` 的宿主显式停止它。这里复用的是**运行中的实例**，不是缓存的选择答案或编译制品。

## 停止实例与释放编译制品

运行 [`artifact_unload.rs`](artifact_unload.rs)：

```sh
scripts/cargo-safe run --locked --example artifact_unload
```

只给 Kernel 一个制品名额。`uppercase` 正在运行时尝试卸载，得到 `ArtifactInUse`；停止并等待清理后，注册 `greeter` 仍因为名额不足被拒绝；显式卸载 `uppercase` 的编译制品后，在同一 Kernel 注册 `greeter` 成功。

示例只注册、不启动 `greeter`：它运行时还需要 `uppercase`。使用固定交付包，不改文件，不构建 guest。

## 高级观测：保留 Builder 便利入口

[`profiler.rs`](profiler.rs) 读取同一份固定 runtime，刻意保留 `Kernel::builder().profiler(...).policy(...).config_file(...).prepare()`，与 interaction 的展开写法对照。Builder 是一次性准备入口，不是第二个运行时，返回的仍是 Kernel 与启动 Operation。

```sh
scripts/cargo-safe run --locked --example profiler
scripts/cargo-safe run --locked --example profiler -- crates/ostler/examples/runtime.toml
```

它驱动初始化并显式停止，然后把 `profiler.snapshot()` 的阶段、父子/提交关联、历时和结果展示到 stderr；stdout 为空。即使准备或初始化失败，也先展示已获得的记录再返回错误。应用 UI 可以直接消费结构化快照，无需解析这些文本。

默认最多 64 条活动记录、最近 256 条完成记录，解释前检查 dropped/evicted。历时包括宿主暂停推进和嵌套等待，不是 CPU 时间；父子阶段不能相加。parent 是包含关系，cause（submitted_by）是提交来源。完整边界见[主 README](../../../README.md#可选的生命周期观测原型)。

## 从 Cargo 项目构建并发布一个插件

[`build_plugin.rs`](build_plugin.rs) 接收 Cargo 清单路径、工作区内的包名和一个新交付目录。选中的 Rust 插件需要依赖 `kernel-sdk`，并在 `[lib]` 中声明 `crate-type = ["cdylib"]`。

```sh
rustup target add wasm32-unknown-unknown
scripts/cargo-safe run --locked --features packaging --example build_plugin -- crates/ostler/examples/plugins/Cargo.toml example-uppercase target/uppercase-package
scripts/cargo-safe run --locked --example minimal -- target/uppercase-package
# stdout: HELLO
```

工具从传入清单所在目录用 Cargo 构建 `wasm32-unknown-unknown` 的 release 库，从 Cargo 的构建消息选取该包的 Wasm 产物，再用 `PluginPackager` 发布 `plugin.toml` 和 `plugin.wasm`。插件项目的 Cargo 配置和锁文件按通常规则生效，外层命令的 `--locked` 只约束作者工具自身的构建。

Cargo 的诊断写到 stderr，发布成功后 stdout 输出带引号的包目录。编译失败时不会发布包，交付目录已存在时返回错误并保留原内容。Cargo 的编译中间产物仍由项目自己的构建目录管理。

## 单包发布：配置、结果与拒绝覆盖

阅读 [`packaging.rs`](packaging.rs)，只看一个真实 core 如何成为目录包，不创建 Kernel、不生成集合索引，也不启动插件：

1. `PluginPackager { max_component_bytes }`：沿用预期宿主的 `Limits` 输出预算；这不是输入读取、编码 CPU 或内存限制。
2. `package(core, directory)`：完整准备后发布到显式指定的新目录，首次失败就返回错误。
3. `PackagedPlugin::manifest()` / `directory()`：获取生成身份及交付路径。
4. 再次发布到同一路径，匹配 `PackagingError::TargetExists`；明确展示调用者可以换新路径，而不是删掉旧包或忽略任意错误。

这个示例需要真实 core 输入；仓库现有 `packages/*/plugin.wasm` 是 component，不能反过来当 core。可显式构建已有 uppercase 插件，然后运行：

```sh
rustup target add wasm32-unknown-unknown
scripts/cargo-safe build --locked --release --manifest-path crates/ostler/examples/plugins/Cargo.toml -p example-uppercase --target wasm32-unknown-unknown --target-dir target/packaging-example-guests
scripts/cargo-safe run --locked --features packaging --example packaging -- target/packaging-example-guests/wasm32-unknown-unknown/release/example_uppercase.wasm target/packaging-demo-v1
# 示例完成后，独立 guest 编译中间产物可清理；生成的目录包仍保留。
scripts/cargo-safe clean --manifest-path crates/ostler/examples/plugins/Cargo.toml --target-dir target/packaging-example-guests
```

阶段与包身份写 stderr，最后会显示 `TargetExists` 已处理；stdout 输出转义后、带引号的包目录。示例内部第二次发布的拒绝是预期演示，因此首次运行成功退出；外部重新运行并指定已有目录时，第一次发布就失败，stdout 为空，不删除或续写交付物。重跑需保留/重新提供 core 并选择另一个新目录；示例不自动重建 guest。

输出包归调用者管理，不自动清理、不修改固定 `crates/ostler/examples/packages`；`Cleanup` 等非预期错误向外返回，原始错误与残留位置遵守库契约。成功打包不证明运行时 ABI 正确，也不切换集合或实例。平台及发布限制同下方维护入口；Linux 已验证，不据此声称 macOS／Windows 已实测。

## 仅修改插件时：重新生成交付包

日常运行上面的宿主不需要这些步骤。只有修改 `crates/ostler/examples/plugins` 的 Rust 声明或实现后，维护者才显式编译并打包：

```sh
rustup target add wasm32-unknown-unknown
scripts/cargo-safe build --release --manifest-path crates/ostler/examples/plugins/Cargo.toml --target wasm32-unknown-unknown --target-dir crates/ostler/examples/plugins/target --locked
scripts/cargo-safe run --features packaging --locked --example prepare_plugins -- crates/ostler/examples/plugins/target/wasm32-unknown-unknown/release dist/example-delivery-v2
# 打包完成后清理本次独立 guest workspace 的编译中间产物。
scripts/cargo-safe clean --manifest-path crates/ostler/examples/plugins/Cargo.toml --target-dir crates/ostler/examples/plugins/target
```

[`prepare_plugins.rs`](prepare_plugins.rs) 必须接收 **core 输出目录** 和 **尚不存在的新交付根目录**。它先创建缺失父目录，再用 `create_dir` 原子占用交付根目录；已有目录（包括空目录和 `.`）、文件及有效／悬空符号链接均拒绝，不采用先检查再创建。随后读取 `example_uppercase.wasm`、`example_greeter.wasm`，调用 `PluginPackager` 将最终组件及清单发布到新根下的 `{uppercase,greeter}`，再用 `build_collection_index` 生成共同索引，以 `create_new` 创建 `plugins.toml` 并完整写入，绝不覆盖。它不调用 Cargo、不执行插件，也不自动删除构建目录；不会被正常宿主隐式调用，不改写仓库固定的 `crates/ostler/examples/packages`。

SDK 将清单嵌入 core module；打包后才是可安装的 component。维护者不手写第二份 plugin.toml。单包先验证元数据和输出大小，以 `tempfile` 在同父目录暂存完整两文件，关闭句柄后严格 no-replace 发布；已有目标或竞争者创建的目标不会被覆盖。Unix 权限遵守普通新建目录／文件与 umask，Windows 遵守父目录 ACL 继承。生成索引核对外部与内嵌声明并计算最终组件 SHA-256。交付根不是集合事务：失败可能留下已完成的包或部分索引，下次须选择另一个新根，不自动续写、回滚或切换集合／运行实例。必须完成全部打包和索引生成后再运行、分发或提交最终包；固定交付物的替换及配置切换由维护者明确安排。交付目录不保存 core module 或 guest 编译缓存。

`packaging` 才启用可选的 `tempfile` 及系统绑定：Linux／macOS 使用 `rustix`，Windows 使用 `windows-sys`。严格发布分别使用 Linux `renameat2(RENAME_NOREPLACE)`、macOS 排他 rename、Windows `MoveFileExW`（不设置替换或复制标志）。其他平台或内核／文件系统缺少能力时明确失败，不降级为普通 rename、覆盖、跨盘复制或备份回滚。保证限于稳定、可信父路径下的本地文件系统，不承诺 fsync／断电持久性、远程文件系统语义、恶意父路径替换防护或沙箱；异常退出可能留下暂存包，提交后返回前退出也可能已发布完整包。正常失败尽力清理本次暂存内容，清理失败保留主错误及残留位置，不清理调用者的目录树。

正式 CLI 在独立的 `kernel-cli` crate，见[主 README](../../../README.md#cli)。这里的维护入口只演示库打包 API，不是额外的运行时 CLI。
