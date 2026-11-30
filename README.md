# ostler

一个可嵌入应用的 Rust / WebAssembly 插件宿主库原型。插件独立编译，宿主在运行时接收并启用组件，不为新业务能力重新编译。附带的 CLI 和 examples 是库的消费者，不接管你的应用主循环。

作者接口支持专有普通 Rust impl 和共享 Rust trait；动态边界是 WIT / Component Model，不传 Rust vtable，也不使用跨制品 `TypeId`。业务能力名、精确版本和字节协议由插件双方约定，宿主不包含 echo、搜索、UI 等业务分支。

设计说明在 [`docs/`](docs/src/SUMMARY.md)。用 mdbook 打开：`mdbook serve docs`。那本书讲为什么这样设计、类型各自代表什么、一次启动怎么走；API 细节仍以源码和 `cargo doc` 为准。

## 第一版范围

已实现的代码路径包括目录插件包登记、运行时配置驱动管理、声明驱动装配、显式绑定、依赖检查、批次初始化、调用队列、嵌套准入、停止和基本限额；验证结果见 `records/pi/reports/` 与 `records/omp/reports/` 中对应报告。

- 每实例一个 Store；普通调用只能使用当前能力与方法声明允许的依赖，缓存的 WIT capability resource 也逐次复核。
- 不提供 WASI、文件、网络、进程或任意非受控宿主回调；宿主原生能力需通过 `HostProvider` + `Manifest` 显式登记，与 Wasm 实例共用同一准入、依赖授权、独占执行槽、字节限长、停止保护和 `catch_unwind` 故障隔离边界。
- 不实现插件市场、签名归档、事件、hook、通用后台任务、在线撤权、状态迁移或无停顿升级。
- 同一个 Kernel 接收清单和 **Wasm component 字节**（支持通过 `Kernel::compiler()` 脱离 `&mut Kernel` 在工作线程无锁编译后再 `install_compiled` 登记），也提供可选单包与集合目录包按需登记入口；不接受不可信的原生编译缓存。
- 这是内存内原型，不是完整的不可信插件分发或操作系统资源隔离方案。

## 代码归属

```text
crates/
  ostler/
    src/
      lib.rs                   统一公共导出；内部目录不构成新的公开 API
      kernel/mod.rs            唯一运行时所有者、构造、授权入口及宿主驱动
      kernel/artifact.rs       制品身份、无状态编译（ArtifactCompiler）、登记和制品声明查询
      kernel/host.rs           受控宿主能力提供者（HostProvider）登记与 panic 隔离执行
      kernel/state.rs          实例身份、来源（Wasm/Host）、权威状态、快照、实例声明及结束历史
      kernel/calls.rs          能力句柄、精确版本绑定、HostClient、命令准入、FIFO 队列及嵌套调用
      kernel/slot.rs           Wasm/Host 统一独占执行槽、解锁通知及排空等待
      kernel/lifecycle.rs      激活/停止入口、依赖预检、批次提交及失败收尾
      component.rs             Wasmtime Component Model、生成绑定及宿主 imports
      assembly/mod.rs          授权候选选择、依赖展开及无副作用装配计划
      assembly/activation.rs   装配执行、批次回执及按依赖逆序停止
      config/mod.rs            源中立运行配置、文档解析及装配请求转换
      config/builder.rs        一次性准备并交回 Kernel 和启动操作
      config/application.rs    向已有 Kernel 应用配置，不拥有运行时
      limits/mod.rs            实际执行限额及校验
      limits/overrides.rs      参数请求及可选的宿主覆盖约束
      policy.rs                程序侧行为授权，不从运行文档反序列化
      package/mod.rs           目录包协议、限长读取及不可变描述
      package/registry.rs      目录授权、制品登记、包查询及批量加载回执
      package/build.rs         可选打包 API，不创建 Kernel 或执行插件
      package/publish.rs       私有 no-replace 平台适配，不复制、不替换已有目标
      client_generation.rs     可选具名 guest/host 字节客户端生成，纯清单到源码转换
      manifest/mod.rs          业务声明及精确契约
      manifest/artifact.rs     Wasm 产物中的声明元数据提取
      profiler.rs              可选生命周期记录、有界存储和宿主快照
      observation.rs           私有 tracing 阶段与异步上下文；与 Profiler 独立
      operation.rs             操作观察者、结果及排队取消
      error.rs                 运行及配置/包管理的结构化错误
    examples/            宿主示例、作者源码、预构建插件包及维护打包入口
    tests/               库集成测试与真实 guest 夹具
  sdk/                   guest 作者接口
  sdk-macros/            生成客户端、注入、分发及产物元数据
  policy-macros/         编译期解析宿主策略并生成授权调用
  cli/                   kernel-cli crate，生成 kernel bin
    src/main.rs          入口、参数错误与进程退出
    src/args.rs          clap 类型化命令及互斥输入
    src/commands.rs      package / inspect / call 的宿主编排
    tests/               真实 guest 的命令行行为验证
wit/plugin.wit           唯一的固定动态交换协议
```

核心仍是一个宿主 crate；SDK 面向独立 guest 编译。`crates/sdk-macros` 属于作者接口，`policy-macros` 只适配宿主策略；单独成包是 Rust 过程宏的编译要求，两者都不依赖 Wasmtime 或增加运行时所有者。模块边界不自动成为公共 API，Wasmtime 生成类型也不从宿主包入口发布。

已有子模块的模块入口统一放在 `src/<模块>/mod.rs`，相关实现留在同一目录，减少 `src/` 顶层文件；简单模块不因此强拆子文件。目录迁移不改变模块名称、可见性或公共 API。

CLI 的 clap、JSON 展示和命令行生命周期编排只存在于 `kernel-cli`，不进入核心库依赖。虚拟工作区的默认成员为 `crates/ostler`；普通根目录 `cargo build` 只构建库，CLI 使用 `-p kernel-cli` 显式构建。`--workspace` 才覆盖全部成员；原根包二进制入口已移除，不保留旧位置参数协议。

Kernel 是唯一公共运行时所有者，不另套 Manager。`kernel/` 只承载运行机制；配置、目录包、装配、限额、策略和观测各有独立归属，通过同一个 Kernel 应用操作，不维护平行的运行状态。`impl Kernel` 随职责放在对应模块，而不是全部堆在 `kernel/mod.rs`。目录来源元数据随制品保存；包查询派生自同一份状态。RuntimeConfig 是原生值或文档提供的运行选择，BehaviorPolicy 是程序行为授权，Limits 是实际执行值；可选 LimitAllowance 只约束显式参数请求。Builder 是一次性构造输入，AssemblyRequest／EnabledPlugins 是请求与回执，都不另建运行时。

后续工作见[待办索引](records/pi/todos/index.md)；待办方向不代表已经实现或已获实施授权。

## 构建

要求 Rust 1.97 或更新版本。锁文件固定依赖解析结果；Wasmtime 为 50.0.1，guest 绑定为 wit-bindgen 0.63.0。

```sh
rustup target add wasm32-unknown-unknown
cargo check --workspace --all-features --locked -j2
cargo test --workspace --all-features --locked -j2
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -j2 -- -D warnings
cargo doc --workspace --all-features --no-deps --locked -j2
```

示例消费者测试直接读取仓库交付的 `crates/ostler/examples/packages`；需要原始 core 的 SDK／打包测试仍显式构建独立 Rust guest，再使用 `wit-component` 包装为真实组件。无需安装 `cargo-component` 或 `wasm-tools`；第一次需要下载依赖。嵌套构建继承 `CARGO_BUILD_JOBS`，未设置时默认一个编译任务；外层 `-j` 不等于测试线程数，也不能约束其他进程。

### WSL／受限内存环境

推荐使用仓库提供的受限入口，而不是同时启动多个 Cargo 验证进程：

```sh
scripts/cargo-safe check --workspace --locked
scripts/cargo-safe test --workspace --locked
```

该入口要求 Bash、flock、启用 memory controller 的 cgroup v2 和可用的 systemd 用户管理器。它为 Cargo 及其全部子进程设置 **3 GiB 内存、256 MiB swap** 上限；组内进程触发 OOM 时终止整个服务，失败通过退出码返回，不降级为无限制执行。默认设置 `CARGO_BUILD_JOBS=1`、`RUST_TEST_THREADS=1`，不要再传入扩大并发的 `-j` 或 `--test-threads`。

同一仓库的受限入口使用非阻塞文件锁互斥；重复启动会立即失败。命令退出或收到 INT／TERM 后停止对应服务。入口保留调用方的环境和工作目录，不修改 WSL、编辑器或系统全局配置。独立运行的语言服务器、模型服务及绕过此入口的 Cargo 不在其限制内。

## 可运行示例

库的正式示例放在 [`crates/ostler/examples/`](crates/ostler/examples/README.md)。插件源在 `crates/ostler/examples/plugins`，预构建产物随仓库交付在 `crates/ostler/examples/packages`；正常宿主只加载交付包，不隐式编译或打包。先直接运行，无需 Wasm target 或 `packaging` feature：

```sh
scripts/cargo-safe run --locked --example minimal
# stdout: HELLO
scripts/cargo-safe run --locked --example interaction
# stdout: Hello, ADA!
scripts/cargo-safe run --locked --example profiler
# stdout 为空；stderr 为生命周期观测表。
```

`minimal` 和 `interaction` 的阶段说明与错误写 stderr，业务响应在显式停止成功后写 stdout。默认路径从构建时的仓库位置定位，不依赖运行期工作目录；包缺失、校验或编译失败会真实报错，不自动重建。

| 示例 | 学习内容 |
| --- | --- |
| [`minimal`](crates/ostler/examples/minimal.rs) | 单个组件的读取、声明提取、安装、激活、驱动、调用、停止 |
| [`interaction`](crates/ostler/examples/interaction.rs) | 显式读取配置与集合、纯转换请求、装配并查看计划、准备、驱动、调用、逆序停止 |
| [`assembly_choices`](crates/ostler/examples/assembly_choices.rs) | 内嵌 TOML、一次获取多处歧义、复用宿主选择；只规划，不启动插件 |
| [`existing_provider`](crates/ostler/examples/existing_provider.rs) | 用实例 ID 跨批次复用运行中的提供者；停止消费者后再调用原提供者 |
| [`artifact_unload`](crates/ostler/examples/artifact_unload.rs) | 区分停止实例与卸载制品；在同一 Kernel 里释放额度并注册另一份包 |
| [`profiler`](crates/ostler/examples/profiler.rs) | 保留 Builder 便利入口，展示宿主持有的结构化观测，失败后仍可查询 |
| [`build_plugin`](crates/ostler/examples/build_plugin.rs) | 从 Cargo 插件项目构建 `wasm32-unknown-unknown` 产物并发布为目录包 |
| [`packaging`](crates/ostler/examples/packaging.rs) | 配置单包输出预算、发布到新目录、查看结果并处理 `TargetExists`；需要真实 core 与 packaging feature |
| [`plugins/`](crates/ostler/examples/plugins/) | uppercase 用共享 Uppercase trait；greeter 用专有普通 impl，并通过 UppercaseClient 调用依赖 |
| [`packages/`](crates/ostler/examples/packages/) | 两个固定目录包及共同 `plugins.toml` 索引，正常运行的实际输入 |
| [`prepare_plugins`](crates/ostler/examples/prepare_plugins.rs) | 仅维护时调用打包和索引 API；不执行 Cargo 或插件 |

interaction 无参数选择默认案例，也保留通用显式格式：

```sh
scripts/cargo-safe run --locked --example interaction -- crates/ostler/examples/runtime.toml welcome example:greeter greet Ada
# stdout: Hello, ADA!
```

查看真实启动失败诊断：`scripts/cargo-safe run --locked --example interaction -- --low-memory`。固定包不变；实例化失败时输出失败实例与回滚情况，预期以状态码 1 退出。

它的源码逐阶段展示库设计，不将加载和装配藏进 Builder。只有修改插件时才显式 build 并运行 `prepare_plugins <core-output-directory> <new-delivery-root>`，在全新交付根目录生成组件、清单和索引后清理 guest 编译中间产物；完整维护命令、两个作者入口的区别和失败语义见 [`crates/ostler/examples/README.md`](crates/ostler/examples/README.md)。

依赖选择单独见 [`assembly_choices`](crates/ostler/examples/README.md#批量装配歧义与复用选择)；输出是宿主演示如何消费库返回的数据，不需要额外配置文件。

单包 API 教学另见 [`packaging`](crates/ostler/examples/README.md#单包发布配置结果与拒绝覆盖)：显式构建已有 core，再按源码四步阅读，不与固定集合维护入口混用。

## 嵌入宿主

使用顺序是：

1. `Kernel::new(Limits)` 创建宿主。
2. `install(manifest, component_bytes)` 校验声明、ABI 和 imports，并编译组件；不执行插件。若不想在编译期间独占 `&mut Kernel`，可先通过 `kernel.compiler()` 获取可跨线程的 `ArtifactCompiler` 在工作线程调用 `compile(manifest, bytes)`，再回到主循环调用 `kernel.install_compiled(compiled)`。若需由宿主直接向插件提供受控原生能力，可通过 `kernel.register_host(name, manifest, provider)` 登记 `HostProvider`。
3. `assemble(AssemblyRequest)` 按授权候选（`ArtifactId`、集合 `PackageRef` 或通过 `PackageRef::read(dir)` 延迟读取的单包目录）生成完整绑定计划，再 `prepare_activation(plan)` 只准备选中组件并提交激活；也可直接 `activate(Vec<InstanceSpec>)` 显式指定已安装制品及全部绑定。
4. 应用驱动 `kernel.drive().await` 或在自己的主循环中调用 `kernel.poll(cx)`，再读取操作的 `wait().await` 结果。
5. `capability(id, name)` 或精确版本绑定 `capability_exact(id, name, version)`（以及生成的 `HostClient`）获取宿主调用句柄，`submit(handle, method, bytes)` 入队普通请求，同样由宿主驱动执行。
6. 显式停止消费者，再停止提供者。`stop` 不隐式级联。

`Operation` 是观察者，不是工作本身。丢弃观察者或暂停 `drive` 不会丢弃已经入队的工作；之后可以继续驱动。不能在唯一推进线程上只阻塞等待 `Operation` 而不驱动 Kernel。Kernel 本身被丢弃则是非优雅终止，不会代替显式调用 guest stop。

### 运行时装配

启用根、候选实例及允许复用的 ID 都可以来自运行时输入；宿主无需在源码中预先知道两个插件之间的依赖边。以下是库调用片段，`allowed_new_instances` 是宿主允许启动的 `InstanceCandidate` 集合，不是所有已安装制品的隐式授权；候选来源可以是已安装 `ArtifactId`，也可以是集合中的 `PackageRef`。已准备的 `InstanceSpec` 也能转换为制品来源候选。

```rust
use ostler::AssemblyRequest;

let mut request = AssemblyRequest::new([requested_root]);
for spec in allowed_new_instances {
    request = request.allow_start(spec);
}
for id in allowed_running_providers {
    request = request.allow_existing(id);
}
let plan = kernel.assemble(request)?;
// 可先检查 plan.starts()、reused()、initialization_order()，再决定执行。
let activation = kernel.prepare_activation(plan)?;
kernel.drive().await;
let enabled = activation.wait().await?;
```

- 选择只来自本次 allowlist；安装不等于授权。`allow_start` 的候选只有被根或依赖选中才启动，`allow_existing` 只复用 Running 实例。此授权是可信宿主的装配策略，不是 OS 沙箱或全局动态撤权系统。
- 必需依赖按能力名及精确版本选择：在当前允许的候选中，唯一匹配者自动绑定，多个候选时可使用宿主确认的旧选择。缺失返回 `AssemblyError::MissingProvider`，只匹配无权启动的目标则返回权限错误。自动选择排除实例自身。
- `AssemblyError::AmbiguousProviders` 一次返回本轮可确定的歧义，每条包含消费者、依赖别名、所需能力和可选目标。宿主用 `choose` 得到 `ProviderChoice`，通过 `AssemblyRequest::with_provider_choices` 重新规划；未选分支暂不展开。选择只在候选集合与身份完全匹配时适用，不绕过权限或图校验。
- 记忆由宿主按用户和配置范围保存；库不读写缓存。集合包的选择可用 `persistent_parts` / `from_persistent` 往返，带本地制品或运行实例身份的选择仅在原 Kernel 有效。
- `InstanceCandidate::bind` 可显式覆盖；目标必须在同一请求授权范围内，配置无效直接报错，不偷偷选另一个。未显式绑定的可选依赖保持缺席，不自动拉起其他插件。低层 `InstanceSpec::bind` 继续服务显式激活。
- 宿主可从 `AssemblyError` 定位错误的显式绑定：`UndeclaredBinding`（消费者未声明别名）、`TargetNotAllowed`（目标不在本次允许列表）、`IncompatibleBinding`（目标不提供所需能力或版本）都携带 `instance`、`alias` 和 `target`；最后一项还携带所需的 `capability`。配置转换可能先返回 `ManagementError::TargetNotAllowed`；这些错误均不触发自动改绑。
- 请求中的 `InstanceCandidate.bindings` 仍只填目标。成功计划的 `starts()` 返回 `&[PlannedInstance]`；以前读取 `bindings[alias]` 的代码改读 `.target`，另可用 `.reason` 区分唯一合格、显式绑定或采用宿主答案。没有绑定的可选依赖不产生条目。
- `assemble` 不读文件、不编译组件、不执行 guest、不创建实例或预约名字。所有候选身份与覆盖声明需有效；只有被选中的新实例会继续展开依赖、检查环及数量。
- `starts()` 保持入选候选的 `allow_start` 插入顺序；`initialization_order()` 是依赖先行顺序。准备按来源去重，不把同一制品的多个实例合并；`EnabledPlugins` 保留名称映射、实际复用项和逆序停止依据。
- 计划已确定的绑定不会因后来安装插件而重选；执行前仍校验实时状态，提供者已停止、名字占用或额度不足会失败。它不是一次保证成功的资源预约。
- `Error::ActivationFailed { at, cause, cleanup }` 表示已进入启动流程并触发回滚。`at` 为 `ActivationSite::Instantiate(instance)`、`Init(instance)` 或整批的 `Publish`；实例的 `id`、`name` 不依赖历史保留。`cause` 是启动首因，`cleanup` 只列逆序清理中失败的项，每项有自己的 `instance` 和 `error`。清理无报错不代表外部副作用已撤销。启动前校验失败仍直接返回原错误。
- `artifact_manifest(id)`、`instance_manifest(id)` 返回权威清单的拥有副本；修改副本不修改内核。Ended 实例清单仅在其历史尚保留时可查，查到不表示可用。

内核不负责自动下载、扫描目录或实时改绑。目录登记、装配和启动可分别使用；宿主可以从自己的 UI、数据库或配置系统构造 `AssemblyRequest`，不必采用下面的 TOML 适配。

### 目录包与运行时配置

目录包固定使用 `plugin.toml` 和 `plugin.wasm`。Rust 作者宏将身份、能力、命令和依赖嵌入编译产物，打包工具提取并生成清单；不维护第二份手写表，也不新增运行时 `describe()`。包目录名、插件身份、实例名和能力名是不同概念。

第二层应用可启用宿主 crate 的 `packaging` feature，直接调用打包 API，再自行提供 CLI、构建入口或 UI；第三层插件开发者不必依赖 Kernel 的可执行工具：

```rust
use ostler::{Kernel, Limits, PluginPackager};

let limits = Limits::default();
let packager = PluginPackager {
    max_component_bytes: limits.max_component_bytes,
};
let package = packager.package("plugin.core.wasm", "dist/greeter")?;
let mut kernel = Kernel::new(limits)?;
let registered = kernel.register(package.directory())?;
```

输出目录固定含 `plugin.toml` 和 `plugin.wasm`，不开放各自路径或文件名配置；`package.manifest()` 可查看生成身份。目标必须不存在：已有包、空目录、文件、有效或悬空符号链接及 `.` 均拒绝，更新须选择新目录。打包先验证嵌入清单、组件编码后的清单一致性及输出大小，再在目标同父目录以 `tempfile` 暂存完整包，关闭写入句柄后严格 no-replace 提交整个目录；提交原语阻止竞争覆盖，不以预检查保证。允许创建缺失父目录，失败可能留下空父目录；暂存清理尽力执行，清理失败保留主错误及残留位置和原因。Unix 交付权限遵守普通新建目录／文件与 umask，Windows 遵守父目录 ACL 继承。该大小限制不约束输入读取、编码 CPU 或宿主分配。实际 Kernel 仍检查其限额、ABI 和加载授权。

`packaging` 可选启用 `tempfile` 和平台系统绑定（Linux／macOS 的 `rustix`、Windows 的 `windows-sys`）；只消费包的应用无需启用。支持边界是稳定、可信父路径下的本地文件系统：Linux 使用 `renameat2(RENAME_NOREPLACE)`，macOS 使用排他 rename，Windows 使用不含替换或复制标志的 `MoveFileExW`。不支持严格操作时失败，能明确识别时返回 `PublicationUnsupported`；例如 Unix `EINVAL` 也可能表示非法路径关系，保留其原始 IO 原因，不猜测为不支持。任何失败都不退回普通 rename、逐文件覆盖、跨盘复制或备份回滚。不承诺 fsync／断电持久性、NFS／SMB 等远程文件系统语义、恶意父路径替换防护或文件系统沙箱，也不防护任意并发删除／修改。进程异常终止可能留下暂存目录，提交后返回前终止也可能已发布完整包；这不是可回滚或可幂等重试的事务。打包不调用 Cargo、不执行 guest、不需要运行中的 Kernel，也不自动切换集合索引、PackageRef 或运行实例。

#### 部署集合与按需加载

`plugins.toml` 是一次明确部署的完整清单，不是根据修改时间猜测有效性的缓存：

```text
plugins/
├── plugins.toml
└── packages/
    ├── counter-2.3.1/
    │   ├── plugin.toml
    │   └── plugin.wasm
    └── report-1.0.0/
        ├── plugin.toml
        └── plugin.wasm
```

`build_collection_index(root, relative_package_directories, &CollectionLimits)` 逐包有界读取明确给出的目录，比较外部清单与最终组件内嵌清单，计算 SHA-256，返回确定性 TOML，不写盘或创建 Kernel。部署者将结果与完整包目录一起发布；包内容不原地修改，版本切换、旧目录保留和删除均不由 Kernel 自动管理。

宿主已有部署元数据时，可直接用 `PackageRef::from_declaration(directory, manifest, expected_sha256)` 构造候选并传给 `InstanceCandidate::new`。摘要是完整 `plugin.wasm` 的 32 字节 SHA-256。构造时固定目录并校验清单，此时目录可以尚未创建。选中该包后，Kernel 按目录授权和已验证制品的复用规则准备组件；首次加载会核验摘要和内嵌清单。这条路径无需 `plugins.toml` 或包内的 `plugin.toml`。

`PluginCollection::read(index_path, &CollectionLimits)` 只读取索引，固定集合根目录并校验格式版本、身份、相对路径、摘要格式和嵌套 Manifest。它不读取各包 TOML 或 Wasm，不证明依赖完整、ABI 有效或实际可启动。`collection.package(&PackageId)` 精确查询并返回绑定此快照的 `PackageRef`，不是提前分配的 `ArtifactId`。

```rust
use ostler::{AssemblyRequest, CollectionLimits, InstanceCandidate, PackageId, PluginCollection};

let collection = PluginCollection::read("plugins/plugins.toml", &CollectionLimits::default())?;
let package = collection.package(&PackageId {
    id: "example:counter".into(),
    version: "2.3.1".parse()?,
})?;
let request = AssemblyRequest::new(["counter"])
    .allow_start(InstanceCandidate::new("counter", package));
let plan = kernel.assemble(request)?;
let startup = kernel.prepare_activation(plan)?; // 同步校验选中内容、编译并提交
kernel.drive().await;
let enabled = startup.wait().await?;
let stopped = kernel.stop_batch(&enabled).await;
if !stopped.is_success() {
    return Err(format!("partial stop failures: {:?}", stopped.results).into());
}
```

准备只加载选中包，不回读子 `plugin.toml`。合法索引中的无关组件即使缺失或损坏，也不影响本次启动。索引不授予权限；准备先按本次请求来源授权。首次使用某个来源目录，必须读取它的组件并验证摘要，即使已有同一制品。身份、清单和摘要匹配的已验证制品无需重新编译；同一插件 ID 和实现版本出现不同内容时拒绝，不自动替换。

需要编译新制品时，内嵌声明检查与编译基于同一次读取的字节。已验证的同一来源复用内存快照，不重新读取磁盘，也不保证磁盘文件仍有效。

集合索引默认最多 8 MiB、1024 个条目；生成时组件读取默认 4 MiB，可通过 `CollectionLimits` 调整。执行时组件仍受实际 Kernel 大小限制，未选择条目不占制品额度。相对路径禁止绝对路径和父目录跳转；路径必须可信稳定，SHA-256 不等于签名，也不构成文件系统沙箱。


宿主配置示例（路径相对于该配置文件）：

```toml
collections = ["./plugins/plugins.toml"]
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
package = { id = "example:greeter", version = "0.1.0" }

[[instances]]
name = "formatter"
package = { id = "example-uppercase", version = "0.1.0" }
```

在应用自己的 async 流程中使用；只有一个 Kernel：

```rust
use ostler::{BehaviorPolicy, Kernel};

let policy = BehaviorPolicy::default()
    .allow_config_read()
    .allow_package_loading()
    .allow_dependency_start();
let (mut kernel, startup) = Kernel::builder()
    .policy(policy)
    .config_file("runtime.toml")
    .prepare()?; // 同步读取/编译并提交；此时还没有执行 guest
kernel.drive().await;
let enabled = startup.wait().await?;
// 用 enabled.instance(name) 找到本批 ID，再 capability / submit / drive。
// 调用失败时也应显式尝试停止，展开的阶段写法见 crates/ostler/examples/interaction.rs。
let stopped = kernel.stop_batch(&enabled).await;
if !stopped.is_success() {
    return Err(format!("partial stop failures: {:?}", stopped.results).into());
}
```

- **只登记无需根或配置对象**：直接 `kernel.load_packages(paths)` 即可；受限 Kernel 会先检查目录授权。它逐项返回报告，没有外层 Result；`register(path)` 是单项可失败入口，均不启动实例。
- `RuntimeConfig` 使用显式 `collections` 索引路径，不接受旧 `packages` 字段，不通过目录内容猜测来源类型。roots 缺少/为空时，Builder / `configure` 在输入及限额校验后返回空启动回执，不读取索引或编译组件；需要预加载时显式调用 `register/load_packages`。
- `assembly_request(&kernel, &collections)` 只将已经读取的集合快照、实例选择和绑定转换为候选，不执行文件 IO。集合中的精确包身份可直接参与规划；无集合时仍可引用宿主已经显式登记的包。输入集合重复身份报错，不按顺序选第一个。
- `collections` 只是候选声明来源；`instances` 才是本次允许启动的候选，未选组件不加载。读取集合是宿主显式 IO 辅助，不携带 Kernel 授权；库主动读取配置索引和加载选中子包时分别检查来源权限。
- **两种安装入口不混同**：目录 `register` 按 id 和精确版本拒绝重复，不同版本可并存；裸字节 `install` 保留宿主直接提供声明的行为，不强制 SDK 内嵌元数据，不占用包登记身份。集合准备必须额外验证摘要与内嵌声明，不能把原始安装当成已验证的包缓存。
- `register` 后读取的是登记快照，不自动刷新磁盘文件。`packages()` / `package(&PackageId)` 不表示实例已就绪；同内容来自多个目录时保留全部真实登记来源，`PackageInfo::directories()` 可查询。集合快照和计划不随着索引文件替换而刷新。
- `allow_existing = ["keeper"]` 表达复用请求，转换时固定为 Running 实例的代际 ID，不是自我授权。受限 Kernel 还需程序用 `kernel.grant_existing(id)` 授予具体就绪 ID，或构造时用 `allow_existing_instances()` 允许复用；装配及直接 activate 都检查。`bindings` 显式选择本次请求范围内的新／旧实例，不合格不回退。
- `RuntimeConfig::read(path)` 把相对集合索引路径解析到给定配置文件的父目录；`parse(text)` 保留原路径，后续显式 IO 按调用时工作目录解释。所有来源都是明确列表，不扫描相邻目录。
- 目录登记同步读盘、校验和编译，不运行 guest。批量登记**不是原子事务**，成功项保留，必须检查失败；不复制、修改或删除包，也不保存安装数据库。
- `configure(config)` 统一处理已有 Kernel 的参数兼容性、集合读取、清单规划、选中包准备与提交，返回 `Operation<EnabledPlugins>` 而不驱动；不再先编译所有来源。计划执行时复核所属 Kernel、授权、绑定、名称和容量，不自动改选提供者。
- 准备失败保留已有 Kernel 中成功新增的制品，并报告本次新增、复用及失败项；加载完成后的复验/提交失败也携带准备报告。Builder 失败则释放临时 Kernel，报告 ID 仅供诊断。所有选中制品准备完成前不提交激活；随后激活失败仍使用原有批次清理。
- `enable(AssemblyRequest)` 在宿主首次轮询时执行相同规划和同步准备，再驱动激活；可能发生文件 IO 和编译，不创建后台线程或绑定执行器。`prepare_activation` 返回 Operation 时准备已完成，取消只取消尚未开始的 guest 激活，不撤销已编译制品。低层 `activate(Vec<InstanceSpec>)` 始终不做包 IO 或编译。
- 提交后丢 future 不取消工作；可继续驱动并通过实例快照恢复管理。停止 future 丢弃时尚未提交的后续停止不会自动补发，可持回执重试。
- 启用回执只记录本批新实例和实际复用信息。`stop_batch` 按本批逆初始化顺序逐项尝试并报告结果，不停止复用提供者或外部消费者，不隐式级联。回执 Drop 不停止。
- 单包清单／运行配置文件各最多 64 KiB，集合使用独立的读取预算，组件按实际 Kernel 大小限制读取；只接受普通文件，符号链接遵循操作系统规则。宿主应提供可信、稳定的本地路径：没有签名验证、恶意并发文件替换防护或文件系统沙箱承诺。

### 程序与文件的配置职责

**程序侧授权行为，运行配置给出选择和参数。** 普通应用不再必须复制一份参数默认表及逐项许可表；也不限制参数只能从文件提供。

- `BehaviorPolicy::default()` 拒绝配置读取、目录加载、额外依赖启动及 Existing 复用。通过 `allow_config_read`、`allow_package_loading` 或 `allow_package_directory`、`allow_dependency_start`、`allow_existing_instances` 明确授权。运行文档不接受这些授权字段；授权方法累加，不会收窄此前较宽的授权。
- `Kernel::with_policy(limits, policy)` 捕获程序初始策略；Builder 同样默认拒绝未授予行为。实例就绪后可用 `kernel.grant_existing(id)` 为后续请求追加精确授权，拒绝跨 Kernel 或 Ended ID，不能由配置触发，不传给同名新代际。低层 `Kernel::new(Limits)` 保留宿主直接控制操作的原有权限，不应作为受限 Kernel 的替代入口交给低信任调用者。
- 目录授权按捕获的绝对路径精确匹配，不 canonicalize、不扫描，不承诺符号链接隔离或 OS 文件沙箱。相对 grant 在构造 Kernel 时固定；目录登记也固定为绝对路径。
- 自动依赖许可约束装配额外加入的非根新实例：即使显式 bind 到它，未列 root 仍需许可。两个实例都在 roots，或宿主直接提交完整 `activate(specs)`，不属于自动补充启动。Existing 必须独立获准。驱动、清理及在途调用不会被启动策略阻断。
- `config_file(path)` 由库在 prepare 中读取，并检查行为许可；`.config(RuntimeConfig)` 接受宿主原生值，不读取配置文件。独立 `RuntimeConfig::read` 是宿主显式 IO 辅助，不是全进程的权限沙箱。两种来源不能同时提供，冲突直接报错、不回退。
- 宿主可把 RuntimeConfig 作为自己配置系统的字段反序列化，然后通过 `.config(value)` 接入。内存值若含相对集合路径，宿主应先按自己文件的位置解析；本库在准备时固定路径，不在 guest 执行时重新解释。
- `config.resolve_limits()` 使用库默认并接受合法参数；高级宿主可用 `resolve_limits_with(&defaults, Option<&LimitAllowance>)`。Builder 的 `.limits(defaults)` / `.limit_allowance(policy)` 也都是可选项，不是普通宿主的必填表。
- `None` 表示没有附加参数策略；`Some(LimitAllowance::default())` 则拒绝所有显式请求。选用策略后，显式值即使等于默认也要批准，超限报错不截断；缺省保留完整默认值，包括 Duration 亚毫秒精度。
- `Kernel::limits()` 查询实际执行值。已有 Kernel 的 `configure` 以当前值为省略基准，显式请求核准后若不同就报 `RequiresNewKernel`，在任何包文件读取前失败；不会忽略参数或在线修改全局限额。独立的 `assembly_request` / `enable` 仍不暗中应用参数。

| 文件 `[limits]` 字段 | 作用范围／单位 | `Limits::default()` 示例值 | 显式 0 |
| --- | --- | --- | --- |
| max_instances | 单 Kernel 的活实例额度 | 64 | 非法 |
| queue_capacity | 每实例等待 root 数，不含执行中 root | 32 | 非法 |
| call_timeout_ms | 从 root 提交计时的软期限／毫秒 | 5000 | 立即过期，不是无限 |
| max_payload_bytes | 请求与响应大小／字节 | 65536 | 非法 |
| memory_bytes | 每个线性内存／字节，不是 Store 或进程总量 | 8388608 | 非法 |
| max_history | 额外保留的终止诊断条数 | 128 | 不保留 |

省略实际使用该入口的完整默认值，不在文件解析层重复填写上表常量。高级许可的期限使用 Duration；LimitExceeded 时间数值以 ns 报告，保留亚毫秒精度。

未知字段、负数、错误类型和超目标整数范围返回 ConfigSyntax；四项非法零返回 InvalidLimit。只有启用附加许可时才可能返回 LimitNotAllowed / LimitExceeded。行为拒绝是结构化 `Error::BehaviorDenied`，与参数非法和文件 IO 错误区分。

**可选 LimitAllowance 只约束显式参数请求，不是全局硬上限。** 省略时可信默认可高于它；实际内存/fuel等执行限制仍由 Kernel/Wasmtime 应用。降低参数也不保证可运行：期限 0 会立即到期，过低内存可能无法初始化。

其余八项本期未加入文件表；仍可经原生 Limits 提供，但这不是把它们永久定义成“程序行为权限”。消息检查仍有 lift 后边界，内存参数不覆盖编译/宿主分配，期限不是硬抢占。目录发现、格式重设计、业务参数、下载和热重载不属于本轮。


### 可选的编译期策略文件

默认启用的 `compiled-policy` Cargo feature 提供 `behavior_policy!` 宏。只用 Rust 构造 `BehaviorPolicy` 的宿主可以设置 `default-features = false`。已关闭默认功能且调用该宏的宿主，需要在 `ostler` 依赖中显式添加 `features = ["compiled-policy"]`。

行为策略既可以继续用 Rust 函数构造，也可以使用下面的编译期宏，无需宿主编写 `build.rs`：

```rust
let policy = ostler::behavior_policy!("host-policy.toml")
    .allow_dependency_start(); // 可选：像函数入口一样继续追加授权
let (mut kernel, startup) = ostler::Kernel::builder()
    .policy(policy)
    .config_file("runtime.toml")
    .prepare()?;
kernel.drive().await;
let enabled = startup.wait().await?;
```

`host-policy.toml` 是**宿主构建输入**，不等于运行用户的 `runtime.toml`：

```toml
config_read = true
package_loading = ["./trusted-plugin-packages"]
dependency_start = true
existing_instances = false
```

- 四项缺省均拒绝。`package_loading` 可以是布尔值或目录字符串列表；`true` 允许任意显式目录，`false` / `[]` 不授权，列表只允许列出目录。它不会扫描目录。
- 源文件路径相对**调用包的 Cargo.toml 所在目录**，不相对 Rust 源文件；也接受显式绝对源路径。编译期读取、解析和校验，坏语法、未知字段、错误类型、空目录、缺文件、非普通文件、非 UTF-8 或超过 64 KiB 会编译失败。
- Cargo 跟踪策略文件：修改后要重新编译。已经构建的二进制不再读取它；不是 `include_str!` 后运行期解析，也不支持策略热更新。
- 目录授权字符串原样保留，相对目录在 **Kernel 构造时**按运行期工作目录固定，与 `allow_package_directory` 相同；不会绑定构建机器的绝对目录。
- 宏返回普通 `BehaviorPolicy`，不是可用于 `const POLICY` 的常量值。可追加 `allow_*`，不能靠追加收紧权限；精确代际 ID 仍须在实例 Running 后由宿主调用 `grant_existing`。
- 宏不接受运行参数、包名单或实例 ID，也不让运行用户文件获得授权能力。构建输入应可信且稳定，不承诺并发替换文件的原子快照。

实际源文件和宿主见 [`crates/ostler/examples/host-policy.toml`](crates/ostler/examples/host-policy.toml)、[`crates/ostler/examples/interaction.rs`](crates/ostler/examples/interaction.rs)。


### 可选的生命周期观测原型

结构化 `Profiler` 记录默认关闭，由宿主程序显式启用，不增加运行配置或授权字段；它不需要 tracing subscriber：

```rust
use ostler::{Kernel, Profiler};

let profiler = Profiler::default();
let prepared = Kernel::builder()
    .profiler(profiler.clone())
    .prepare(); // 无配置也可准备 Kernel，随后使用 install / assemble / activate
// prepared 即使失败，profiler 仍保有已发生的观测。成功后应用仍需显式驱动。
let snapshot = profiler.snapshot();
for record in &snapshot.completed {
    let wall_elapsed = record.elapsed(snapshot.captured_at);
    // 宿主用 phase、session/operation、对象 ID、outcome 绘制表格或时间线。
    let _ = wall_elapsed;
}
```

- `.profiler(...)` 不改变 Builder 默认拒绝行为的策略；需要读文件、加载目录或补充依赖时仍须 `.policy(...)` 授权。`Kernel::new` / `with_policy` 保持原有不采集行为。
- 覆盖 prepare/configure、Engine 创建、文件读取与校验、编译/ABI、装配候选与依赖展开/图校验、激活执行前复核、每实例启动总历时及实例化/init、Ready/Publish 标记、回滚与停止总量。InstanceStart 结束于 Ready，不含等待本批统一发布的时间。编译只归属制品，init 归属实例代际；阶段失败不会把此前已成功阶段改成失败。目录快照复用标记为 Reused，不伪造一次零耗时编译。
- **全部是单调时钟历时，不是 CPU、guest 自身时间或纯内核开销。** QueueWait 是提交到首次推进（或驱动处理取消），含宿主尚未驱动的时间。异步阶段含再次轮询前的间隔、其他工作的交错和依赖调用。父阶段包含子阶段，不直接累加；Ready/Binding 是标记，不作为性能分项求和。
- session 区分构造尝试，包括构造失败；operation 分组真实连续操作。parent 表示时间包含；submitted_by 表示异步工作的提交来源，提交阶段可以先结束。清单规划按候选名称记录，不为尚未编译的包伪造 ArtifactId。Binding 的 Candidate 是计划名称，Instance 是解析后的代际 ID，不等于该提供者属于本批清理对象。
- `Profiler` 是可克隆的宿主持有句柄，不是另一个 Manager。可共享给多个 Kernel，记录带 session 及可用的 kernel/制品/实例身份。失败临时 Kernel 或 Ended 诊断被释放后，这些身份只供诊断，不能保证再次查询对象成功。
- 活动记录和完成记录分别按 ProfileOptions 有界（默认 64 / 256）。活动满则丢弃新记录并累计 dropped；完成满则淘汰最旧完成记录并累计 evicted；零容量合法。字符串标签最多 128 UTF-8 字节，不采集业务载荷、配置全文、完整路径或错误消息，错误详情仍通过原操作结果取得。父记录可能已淘汰，非零丢失计数表示报告可能不完整。
- snapshot 是独立副本，完成项按结束顺序排列，不是增量游标；宿主自行轮询。采集与复制使用短互斥锁，不调用宿主回调、不安装全局 subscriber、不另建后台线程，但并非无锁或硬实时。每个入队操作另持有固定大小的观测上下文，不能用记录容量替代入口节流。
- 丢弃 Operation 不取消工作。仅在驱动处理显式排队取消时记录 Cancelled；Kernel 在工作得到结果前被丢弃则为 Interrupted，不会代替 guest stop。没有捕获到的进程崩溃/OOM 不保证生成终态。
- Profiler 不新增高频普通调用记录，也不提供 CPU/fuel 采样、内存统计、在线切换或增量游标；公共观测 API 仍是原型。普通调用诊断使用下面独立的 tracing 通道。

完整可运行消费者见 [crates/ostler/examples/profiler.rs](crates/ostler/examples/profiler.rs)。采集开销实验（不作为性能阈值）：

```sh
cargo test --locked -j2 --test profiler measure_assembly_collection_overhead -- --ignored --nocapture
```

### 宿主拥有的 tracing 日志

库向统一 target `ostler` 发出 DEBUG `ostler.stage` span 与显式结束事件，包含 `phase`、`outcome`、`elapsed_us` 等字段；调用附带身份、能力、方法、深度、载荷字节数，故障摘要为 WARN，常规拒绝和业务错误为 DEBUG。标签限长并转义控制字符，不记录 payload、业务错误字节、配置全文或原始路径；这不是 guest 日志接口，SDK/WIT 不增加日志能力。

宿主请求 span 仍启用时，过滤库的 DEBUG 阶段不会切断激活故障的提交关联；上下文在异线程推进和取消销毁时也由提交操作恢复。

库不读取 `RUST_LOG`、不安装 subscriber、不创建隐藏线程。嵌入应用自行选择 subscriber；CLI、`interaction` 和 `profiler` 在参数解析成功后初始化一次 stderr、无 ANSI 的 subscriber。`RUST_LOG` 未设置或设置为空都明确为 `off`，例如：

```sh
RUST_LOG=ostler=debug scripts/cargo-safe run --locked -p kernel-cli -- call --config crates/ostler/examples/runtime.toml --instance welcome --capability example:greeter --method greet --data Ada
RUST_LOG=ostler=debug scripts/cargo-safe run --locked --example interaction
RUST_LOG=off scripts/cargo-safe run --locked --example profiler
```

过滤器严格解析且禁用正则匹配；逗号分隔的每条指令均不得带首尾空白，Unicode 空白同样拒绝，以避开上游解析器的字节偏移缺陷。非法过滤器、非 UTF-8 环境值或 subscriber 初始化失败均可见地报错退出，不静默降级。日志只写 stderr，不改变 CLI stdout 的业务字节或最终错误契约。`minimal` 不安装 subscriber。

`Profiler` 与日志是独立通道：`RUST_LOG=off` 只关闭日志，不影响显式启用的有界记录或 `snapshot()`，快照无需 subscriber。tracing subscriber 是受信任宿主代码，不是故障隔离边界：回调可能同步执行、阻塞或 panic；不得回驱或等待同一个 Kernel（生命周期和 guest 执行槽租约可能仍在持有），也应避免在回调中递归访问内核。库在状态、策略和 Profiler 互斥锁外调用 subscriber，但不保证任意重入安全。

一次本机 debug 构建的纯装配微基准（单候选、不执行 guest，轮换顺序 5 轮 × 1000 次，取每轮 ns/op 的中位数）：

| 诊断模式 | ns/op |
|---|---:|
| 两者关闭 | 15453 |
| 仅 Profiler | 20177 |
| tracing Registry + 事件计数 | 36214 |
| tracing 格式化至 sink | 83926 |
| Profiler + tracing 格式化至 sink | 91500 |

格式化测量不含终端 IO 和日志时间戳；它不是实际插件调用吞吐量或性能门槛。这里的关闭状态也不是重构前基线，不能据此宣称接入零开销或没有性能回归。宿主应按需过滤，慢输出和非阻塞写入策略由宿主决定。



### 异步基础设施

内核使用 smol 生态的独立子库 `async-lock`、`event-listener` 和 `futures-lite`：异步锁管理执行槽，通知等待处理忙槽和停止预约，`yield_now` 只用于每条 root 完成后的主动让出。条件等待采用先监听再检查状态，槽解锁、预约释放和排队取消都会唤醒等待者，不靠反复自唤醒检查条件。

这些子库不要求使用 smol 执行器，也不改变应用驱动 `poll`／`drive` 的方式。现有 `futures` 通道和工作集合继续复用。`install` 仍同步编译，不会因内部使用异步锁而变成非阻塞操作；需要隔离编译时，应由宿主安排阻塞／CPU 执行资源。

短时元数据访问仍用 `std::sync::Mutex`，临界区不跨 `await`；不为形式统一把所有锁都改成异步锁。

### 生成的清单格式

```toml
id = "example.echo"
version = "1.0.0"

[provides."example:echo"]
version = "1.0.0"

[provides."example:echo".commands.echo]
```

`provides.<能力名>.commands.<方法名>` 描述当前插件对外提供的入口，不是提供者插件的名字；不同能力可有同名方法。命令必须声明，空命令表不放行任何方法；宿主提交未知方法返回 `Error::UnknownCommand`，不会进入 guest。

消费者的依赖定义一次，多个命令按本地名称引用；一个命令也可以引用多条依赖。例如：

```toml
id = "report-plugin"
version = "2.0.0"

[dependencies.convert]
id = "convert"
version = "1.0.0"

[dependencies.greeter]
id = "greeter"
version = "1.0.0"

[provides.report]
version = "1.0.0"

[provides.report.commands.run]
dependencies = ["convert", "greeter"]

[provides.report.commands.preview]
dependencies = ["convert"]
```

启用配置再把每个本地名称绑定到具体实例；不同依赖可绑定同一或不同提供者。插件版本与能力协议版本独立，协议版本只做精确匹配。未绑定的 `optional = true` 依赖允许缺席，但不能容忍无效绑定或让命令访问未列出的依赖。悬空、重复的命令依赖引用、重复表和未知字段均被拒绝，旧 `[[requires]]` / `[[provides]]` 格式不再接受。

普通调用的依赖列表是允许使用的上界，不是静态分析得到的实际调用图。核在 resolve 与每次资源调用时都检查当前能力与方法，不能把其他命令或初始化时取得的句柄用来绕过限制。生命周期 init/stop 保留使用实例已声明、合法绑定依赖的规则；普通方法恰好叫 init 或 stop 不会变成生命周期入口。

上面展示的是生成物格式，不是要求插件作者维护的源文件。`crates/ostler/examples/plugins` 只维护 Rust 声明；`PluginPackager` 从 Wasm 的 `kernel.plugin.manifest.v1` custom section 提取，缺失、重复或无效元数据均报错，不回退到手写文件。维护示例 `prepare_plugins` 调用该 API，将交付物写入显式指定的全新交付根目录，不改写固定的 `crates/ostler/examples/packages`。`Manifest::from_wasm` 也可供自有构建系统使用；它只解析、不实例化，不能替代安装 ABI 校验或证明业务兼容。

`Kernel::install` 用 `Error::ComponentCompile(_)` 表示引擎无法编译输入，用 `Error::ComponentAbiMismatch(_)` 表示组件已编译、但导入或导出与宿主接口不匹配。原先匹配 `Error::Abi(_)` 的宿主应改为匹配这两个变体；`register` 和批量加载报告通过 `ManagementError::Kernel` 保留相同分类，不需要开启 Profiler 或解析英文报错。

### CLI

独立 `kernel-cli` crate 生成一个名为 `kernel` 的可执行文件：

```sh
scripts/cargo-safe build -p kernel-cli --locked
target/debug/kernel --help
```

以下 `kernel` 指该二进制，可使用绝对路径调用或自行加入 PATH。命令行使用 clap，提供以下子命令：

```sh
# 显式选择尚不存在的包目录；不调用 Cargo。
kernel package path/to/plugin.core.wasm --out-dir ./dist/plugin-v2

# 只读取包清单；不编译或运行组件，不证明包可运行。
kernel inspect ./dist/plugin-v2 --json

# 从已打包插件的清单生成消费端源码；输出父目录必须已存在。
kernel generate-client ./counter-package --capability example:counter \
  --client-name CounterClient --output ./consumer/src/counter_api.rs

kernel call --config runtime.toml --instance welcome \
  --capability example:greeter --method greet --data Ada
```

将以下内容保存为仓库根目录下的 `tools.toml`，即可使用随仓库交付的插件集合。

```toml
format_version = 1
collections = ["crates/ostler/examples/packages/plugins.toml"]
```

```sh
kernel tools --tool-config tools.toml --json
kernel run --tool-config tools.toml \
  --capability example:greeter --method greet --data Ada
kernel run --tool-config tools.toml --interactive
```

- `package` 必须显式指定 `--out-dir <directory>`，目标必须不存在，不默认输出到当前目录，也不追加 `dist/`、插件名或其他子目录。复用库的 `PluginPackager`，严格新目录发布及平台／失败边界与库 API 相同，不调用 Cargo。
- `inspect <package-directory>` 默认显示身份、能力、命令、依赖及命令授权；`--json` 输出 Manifest。它复用 `read_package_manifest` 的固定文件名、64 KiB 限长和普通文件检查，只读 `plugin.toml`，不读取或核对 `plugin.wasm`。
- `generate-client <package-directory>` 同样只读取清单，必须显式指定 `--capability`、`--client-name` 和 `--output`。复用库生成器，不运行 Wasm 或 Cargo。完成校验和源码生成后才创建输出文件；不创建父目录、不覆盖已有文件，IO 写入失败可能留下新建的部分文件。成功时 stdout 输出文件路径。
- `call` 读取运行配置并驱动启动、一次调用和本批显式停止。`--data`、`--input-file`、`--stdin` 互斥；全部省略时发送空字节，不隐式等待标准输入。按配置实际 `max_payload_bytes` 检查输入，文件和 stdin 有界读取；启动准备可同步读取和编译组件，但输入错误在 guest 执行前返回。
- `tools` 按工具配置发现插件，输出命令目录。默认输出文本，`--json` 同时输出已声明的输入 schema。发现阶段读取清单和可选的 `commands.toml`，无需加载 Wasm。
- `run` 按能力和方法选择命令，可用 `--plugin` 和 `--plugin-version` 消歧。校验参数后，只启动目标与所需依赖。声明 JSON 输入的命令接受重复的 `--arg key=value` 或一个 `--json-input` 对象。其余命令接受 `--data`、`--input-file` 或 `--stdin`。`--interactive` 会在执行前提示选择目标或补齐输入，与 `--stdin` 互斥。配置字段和输入规则见[命令行章节](docs/src/cli.md)。
- CLI 程序负责授权。配置文件只提供输入，`run` 仅授权发现所得的包目录及依赖启动。实例随单次调用进程存在。
- `call` 和 `run` 在成功启动后都会尝试清理本批实例，清理失败会报错。成功响应以原始字节写到 stdout，不附加换行或自动包装成 JSON。交互提示、日志和诊断写到 stderr，诊断转义控制字符且不输出 ANSI 颜色。CLI 的退出码为成功 `0`、操作失败 `1`、参数错误 `2`，`--help` 和 `--version` 正常退出。

## 编写插件

独立 guest crate 依赖 `kernel-sdk`。专有功能可以直接导出结构体的普通 impl，无需业务 trait 或共享接口 crate。需要共享契约、多方实现时，用 `#[kernel_sdk::interface(id = "…", version = "…")]` 声明真实 Rust trait，同时生成 `TraitNameClient` 调用代理；Client 也实现该 trait，但调用经 Kernel 转发，不携带提供者业务对象。对照 [greeter 的专有普通 impl](crates/ostler/examples/plugins/greeter/src/lib.rs)、[uppercase 的 trait impl](crates/ostler/examples/plugins/uppercase/src/lib.rs) 和 [共享 Uppercase 契约](crates/ostler/examples/plugins/contracts/src/lib.rs)。

- `#[kernel_sdk::plugin] mod plugin` 的插件 id 和发布版本默认取使用方 Cargo `package.name` 和 `package.version`，支持 `id`、`version` 独立覆盖；不扫描文件、不取宏 crate 自己的版本。普通 impl 导出的能力使用插件 id 和显式的 `api_version`；trait 导出的能力 id/协议版本仍由 interface 独立定义，`api_version` 不覆盖它们。
- 存在实际启用的普通公开导出时，必须声明 `#[kernel_sdk::plugin(api_version = "1.0.0")]`，不回退到插件版本。多个普通导出 impl 共用这一版本；仅有 trait 导出或普通方法全部被 cfg 禁用时不要求填写，也允许为其他构建配置预置该参数。缺参、重复参数及非字符串参数在编译期报错，版本格式沿用清单解析时的 SemVer 校验。
- `#[provider]` 标记唯一的真实结构体；`#[require]` 标记客户端字段，例如 `uppercase: UppercaseClient`（必需依赖）或 `uppercase: Option<UppercaseClient>`（生成 `optional = true` 的可选依赖，未绑定时注入 `None`）。字段名就是绑定名，字段同时作为依赖来源与实际可调用对象。普通字段以各自 `Default` 初始化，不要求 provider 或客户端实现 `Default`。
- `#[export] impl Provider` 仅导出其中的 `pub` 方法；私有方法、`pub(crate)` 方法、关联常量及未标记 impl 中的公开方法都不导出。多个导出普通 impl 合并到插件身份对应的同一能力下，所有公开方法都被 cfg 禁用时不声明该能力。同一能力内的方法不能重复，普通导出身份不能与 trait 导出身份重合；重复身份会导致生成清单被拒绝。
- `#[export] impl Uppercase for UppercaseProvider` 直接导出真实 Rust trait 实现，不再嵌套命令模块、重复 provide 别名或 state 参数。签名和缺失/多余方法由 Rust 编译器约束；不同 trait 的同名方法以 UFCS 分发，不生成私有命令 trait。
- 采用 provider 统一权限：所有导出命令都引用其全部依赖字段。客户端在 init 注入并持有到实例停止，缓存调用仍受核的当前命令授权与撤销检查；不推导任意方法体调用图。
- 元数据通过 Rust 解析跨 crate trait/Client 类型，支持导入重命名和类型别名，不猜测客户端路径。漏标 require 的生成客户端字段因不能默认构造而编译失败。不要求手写 WIT、resolve 字符串或依赖表。
- 当前同步字节 profile 保持 `&[u8] -> Result<Vec<u8>, CallError>`，不暗选 codec；input/output 自动描述仍未实现。支持导出 impl、方法、依赖/普通字段直接 `#[cfg]`；provider 条件变体应将 cfg 放到整个 plugin 模块，不支持项明确报错。
- 原有 `Plugin` / `register_plugin!` / 原始 Client 保留给实际低层消费者和测试夹具；手动绕过作者宏不获得自动声明完整性保证，核仍逐次授权。业务预期错误使用 `CallError::Application`，不用 panic 表达。

trait 保持同步 guest 调用语义，宿主 imports 可通过 Wasmtime 异步执行栈让出给应用驱动；本版同实例仍串行，不把这一策略描述成 Wasmtime 的普遍并发限制。

普通作者直接调用字段上的客户端方法（如 `self.uppercase.convert(payload)`）；解析与构造由 init 适配器完成，宿主无业务分支。低层 `Client::resolve` / `call` 仍接受核授权检查。

不需要公共接口的插件可以直接写：

```rust
#[kernel_sdk::plugin(id = "example:counter", version = "2.3.1", api_version = "1.0.0")]
mod plugin {
    use kernel_sdk::CallError;

    #[provider]
    struct Counter {
        count: usize,
    }

    #[export]
    impl Counter {
        pub fn add(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.count += payload.len();
            Ok(self.count.to_string().into_bytes())
        }
    }
}
```

宿主仍通过 `kernel.capability(instance_id, "example:counter")` 取得句柄，再提交 `add` 方法；普通 impl 与 trait impl 复用清单、依赖授权、调用队列和实例状态，不引入第二套 WIT 协议。跨 Wasm 边界仍调用代理，而非引用提供者结构体；消费端代理由显式客户端生成步骤交付。

### 生成消费端与宿主客户端

启用宿主库的 `client-generation` feature 可调用 `generate_guest_client(&manifest, capability, client_name)` 或 `generate_host_client(&manifest, capability, client_name)`，返回完整的 Rust 源码或 `ClientGenerationError`。两者都是纯转换，不读取目录、创建 Kernel 或写文件；CLI 负责 IO。生成器复用已有的 quote/syn 语法能力，依赖仅在启用该 feature 时加入，不另写 Rust 标识符解析器。

- **Guest 客户端（`generate_guest_client`）**：依据所选 capability 的身份、版本和按名称排序的方法，定义一个包装 `kernel_sdk::Client` 的具名结构体、具名的字节方法及 SDK 元数据/注入实现，不生成业务 trait。
- **宿主客户端（`generate_host_client`）**：生成一个包装私有 `ostler::CapabilityHandle` 的具名结构体，固有方法直接对应声明命令并调用 `Kernel::submit(&self.handle, method, payload)` 返回 `Operation<Vec<u8>>`，同时实现常开的 `ostler::HostClient` trait（`bind` 通过 `Kernel::capability_exact` 校验精确 SemVer 版本；生成的宿主客户端可在未启用 `client-generation` 的宿主 crate 中直接编译使用）。
- 关键字方法自动使用 raw identifier；非法名称、不能转义的保留字、预加 `r#` 的名称和无效清单均被拒绝，不静默改名或默认选取接口。

以上命令生成 `counter_api.rs` 后，消费端只需依赖 `kernel-sdk` 并将该文件作为普通模块编译：

```rust
mod counter_api;

#[kernel_sdk::plugin(id = "example:report", version = "1.0.0", api_version = "1.0.0")]
mod plugin {
    #[provider]
    struct Report {
        #[require]
        counter: crate::counter_api::CounterClient,
    }

    #[export]
    impl Report {
        pub fn run(&self, payload: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
            self.counter.add(payload)
        }
    }
}
```

`counter` 是宿主装配使用的依赖别名；身份与版本由生成客户端携带，无需重复声明或手写方法字符串。宿主仍须通过现有装配规则选择、授权并绑定具体实例；客户端本身不负责发现、下载或启动包。多个客户端独立绑定，需要共享同一实例状态时，宿主须把对应别名绑定到同一实例。客户端持有到实例停止，缓存调用仍逐次经过当前方法授权检查。

插件发布时可同时交付对应客户端源码，也可由消费者从指定包生成；不要求独立 API crate，也不在过程宏中隐式读盘或运行构建。更新时生成到新路径并审阅替换已有模块。清单声明不证明组件实际实现了全部方法，调用仍受运行时检查；生成客户端仅面向 guest，不是宿主 Kernel 句柄的替代品。

本版仍是字节协议：方法名可在消费者编译期检查，具体载荷结构与语义不因此得到校验。版本精确匹配；提供方不升级版本而改变协议的情况，不能靠生成器自动识别。

### 客户端与协议的发布约定

插件版本、能力协议版本和 SDK 版本表示不同的兼容边界，不能互相替代。

**生成源码与 SDK**

- 当前验证使用本仓库生成器与 `kernel-sdk 0.1.0`。首次 `cargo publish` 前，设计仍可调整，应以同一仓库修订确定源码组合；单独固定 `0.1.0` 不能区分未发布的修订，也不是运行时版本检查。
- 生成源码直接依赖 `kernel_sdk::__private::Contract`、`ContractClient`（`#[plugin]` 的 `#[require]` 字段再通过 `__private::Dependency` 统一解析必填客户端与 `Option` 可选客户端）。这些接口承担跨 crate 的源码协作，但首次发布前不因此冻结；有明确收益时可以重构，不为旧设计增加兼容层。
- 修改该边界时，须同步迁移 SDK、生成器、消费者、文档及真实客户端编译/调用验证。发布后的兼容策略另行明确，不承诺旧生成源码可直接用于任意新 SDK，也不新增运行时协商。

**能力协议版本**

- 同一能力 ID 和版本必须保持调用契约一致，包括方法、载荷含义、返回值及错误语义。删除、重命名方法或不兼容地改变这些约定时，须升级能力版本。
- 新增方法对旧消费者可以兼容，但新客户端可能绑定到缺少该方法的旧提供者。当前绑定仅精确匹配 ID 和版本，不声明所需方法集合，因此新增对外方法也应使用新能力版本。
- 仅修复实现且不改变调用契约时，普通导出的 `api_version` 或公共 trait 的接口版本均可不变，插件发布版本可以独立升级。检查方法是否声明不能替代载荷校验；字节协议的业务校验仍由提供方负责。

**普通导出的独立版本**

- `api_version` 只管理合并后的普通导出能力，不是插件全部接口的统一版本；同一插件中的公共 trait 各自维护协议版本。
- 实现版本升级但协议不变时，原消费者 Wasm 可绑定到新实现实例，无需重新生成客户端或重新编译消费者；宿主仍须明确选择和绑定新实例。这不包含热替换、状态迁移或已运行实例的自动升级。
- 协议版本变化时，原消费者会被精确匹配规则拒绝。需要采用新协议时，从对应产物重新生成客户端、重新编译消费者，并调整宿主的包选择和实例绑定；只替换源码文件不会改变已编译消费者中的依赖声明。

**当前保证的边界**

绑定时检查身份和精确版本，调用时检查方法与权限；没有完整方法契约比对、接口指纹或业务语义证明。相同 ID 和协议版本是作者对契约一致性的声明，不是 Kernel 验证出的兼容性结论；同版本删改方法、改变载荷或因 cfg 改变公开方法集合，错误可能到调用时才暴露。现有检查不等于已证明不存在其他缺陷。

暂不添加插件总客户端、强制同实例绑定、内置 codec、自动客户端更新、接口握手或版本协商；这些都不是当前调用链的必要条件，应由具体需求驱动。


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

停止释放实例的 Store，不自动移除编译制品。宿主不用该制品时，可调用 `Kernel::unload_artifact(id)` 同步归还一个制品名额并移除对应包登记。非 Ended 的实例会阻止卸载，`Error::ArtifactInUse` 给出占用者 ID；卸载不等待、不级联停止，也不清除已结束实例的诊断。

计划和排队激活不保留制品。旧 `ArtifactId` 不会随同名包重载而复活；激活执行时重新查验，使用已卸载 ID 的批次不能启动。磁盘包和集合索引不变，仍可按当前授权及索引校验重新加载，获得新 ID。卸载保证归还名额，不保证进程 RSS 立即下降。见 [`artifact_unload` 示例](crates/ostler/examples/README.md#停止实例与释放编译制品)。

### 限额不是完整沙箱承诺

实例数、制品数、组件大小、每实例 root 队列、消息、方法名、资源句柄、fuel、嵌套深度和累计委托次数都有界。`memory_bytes` 限制每块线性内存，适配器最多允许每 Store 16 块，不是整个 Store 的总内存上限。总成本仍受各项乘积影响；低层清单输入大小及 activate／stop 入口节流由宿主负责，目录包和运行时配置的文件入口另设 64 KiB 限长。

组件编译是同步宿主工作，guest fuel 不约束编译期 CPU／内存；生成绑定的 lift 也可能先分配再进行业务长度检查。本版不承诺编译洪峰保护、完整宿主分配硬上限、强实时 deadline、任意宿主 panic／OOM 恢复或操作系统级进程隔离。

## 设计与实现记录

- `records/pi/discussions/2026-10-30-wasm-plugin-kernel.md`
- `records/pi/reports/2026-10-30-wasm-plugin-kernel-report.md`
- `records/pi/discussions/2026-10-31-smol-async.md`
- `records/pi/reports/2026-10-31-smol-async-report.md`
- `records/pi/discussions/2026-10-31-runtime-assembly.md`
- `records/pi/reports/2026-10-31-runtime-assembly-report.md`
- `records/pi/discussions/2026-10-31-plugin-management.md`
- `records/pi/reports/2026-10-31-plugin-management-report.md`
- `records/pi/discussions/2026-11-01-kernel-boundaries.md`
- `records/pi/reports/2026-11-01-kernel-boundaries-report.md`
- `records/pi/discussions/2026-11-01-configuration-boundaries.md`
- `records/pi/reports/2026-11-01-configuration-boundaries-report.md`
- `records/pi/discussions/2026-11-03-compile-time-policy.md`
- `records/pi/reports/2026-11-03-compile-time-policy-report.md`
