# 目录插件包与运行时管理完成报告

任务开始：2026-10-31；完成验证：2026-11-01。
状态：本轮授权范围实现及独立验证完成；本地提交由主代理统一整理，不推送。

## 实现与范围

- 静态 `plugin.toml` 是提供/依赖声明的唯一来源，trait 保留行为实现职责；没有新增运行时 describe、声明宏或第二套生命周期。
- 新增可嵌入 `PluginManager`，同步读取固定目录包 `plugin.toml` + `plugin.wasm`，按插件 id 与精确版本登记到所属 Kernel。只读已有包、内存登记，不复制、删除、持久化或下载。
- `RuntimeConfig` 将包路径、新实例候选、启用根、旧实例授权及显式绑定从源码移至宿主 TOML。只有明确授权的候选参与装配，显式错误不回退。
- 复用已有 assemble/activate/stop、回滚、代际身份和驱动；管理器便捷 async API 不创建线程、不绑定执行器，并保留低层 Kernel/Operation 入口。
- `interaction` 改为配置文件与调用参数入口，不编入插件身份、包路径、候选或依赖边；旧单组件目录参数不再接受。`minimal` 和附带单组件 CLI 保留为低层用途，不冒充通用管理入口。

## 文件与归属

| 文件 | 职责 |
| --- | --- |
| `src/management.rs` | 管理器、登记目录、结构化错误、启用记录与逐项停止结果 |
| `src/management/config.rs` | 宿主策略解析、校验、相对路径解析 |
| `src/management/package.rs` | 包身份、不可变信息、普通文件限长读取 |
| `src/kernel.rs`、`src/lib.rs` | 复用内核组件读取额度的 crate 内查询，公开管理层入口 |
| `examples/interaction.rs`、`examples/runtime.toml` | 数据驱动宿主与样例配置 |
| `tests/management.rs` | 18 项管理层行为测试，含真实组件、目录 IO 与 Unix 专属文件测试 |
| `tests/library_examples.rs` | 迁移真实独立插件/二进制验收，换配置和实例名运行同一宿主 |
| `README.md`、`examples/README.md` | 当前概念、边界和可运行命令 |
| 本任务讨论与报告 | 授权、实施契约、实际验证及遗漏 |

产品、示例和文档均由主代理编写；全部新增/迁移测试由子代理编写，主代理复核断言与源码后独立运行。测试代理配置失败或达到回合上限不视为验收结果；最终以主代理实际命令为准。没有新增依赖或改写父层 Cargo 升级。

## 重点接口复核

这是对本轮新增入口及其交互的聚焦复核，不是完整安全审计。下列均已对照实现与实际调用；单个接口“复核通过”不代表每个输入变体均有独立测试。

| 编号 / 入口 | 输入、结果、所有权与失败边界 | 结论 |
| --- | --- | --- |
| M01 `RuntimeConfig::parse` | 最多 64 KiB 文本，serde/TOML 拒绝未知字段；检查名字、重复根/候选等形状，保留路径；不访问 Kernel 或磁盘 | 通过 |
| M02 `RuntimeConfig::read` | 限长读取普通文件，将相对包路径相对于给定配置文件位置解析；IO、UTF-8、语法错误保留类别/来源；不隐式扫描 | 通过 |
| M03 `RuntimeConfig` / `RuntimeInstance` / `PackageId` 字段 | 可构造的宿主输入，不自动获得运行时有效性；load/plan 重查形状，plan 再查包身份、授权和实时实例 | 通过 |
| M04 `PluginManager::new` | 接管一个既有 Kernel；不扫描、不自动把低层已有制品加入目录，旧 Running 实例可显式授权复用 | 通过 |
| M05 `kernel` / `kernel_mut` / `into_kernel` | 分别为借用查询、低层可变访问、转移 Kernel 所有权；运行态始终由 Kernel 管理，主动替换 Kernel 会使目录 ArtifactId 失效并被现有检查拒绝 | 通过；不得把可变访问当作目录自动同步 |
| M06 `packages` 与 `PackageInfo::{identity,manifest,artifact,directory}` | 仅查询本管理器登记信息；返回快照或只读借用，不表示实例已就绪；路径记录来源，不是实时磁盘绑定 | 通过 |
| M07 `register` | 固定文件名、manifest 校验、同身份拒绝，再限长读取组件并 install；单次失败不登记，成功组件不随文件变化；不实例化 guest | 通过 |
| M08 `load_packages` | 形状校验先于 IO，逐项尝试；成功条目保留，失败有路径和原因，不承诺原子回滚；空来源报告成功不表示已满足启用依赖 | 通过 |
| M09 `plan` | 仅显式候选和 Running 旧实例参与，精确查包、严格绑定；转交现有 assembler 检查拓扑等；不执行、不预约、不分配实例 ID | 通过 |
| M10 `enable` | 保存 starts 名称和逆初始化顺序，调用现有 activate/drive/wait，ID 按 starts 对应；失败交现有回滚；丢提交后 future 不取消工作 | 通过 |
| M11 `EnabledPlugins::{instances,instance,reused}` | 私有构造的启用回执，只记录本批新 ID 与实际复用 ID，不是实时 Running 查询或资源 owner；Drop 不 stop | 通过 |
| M12 `stop` | 按回执新 ID 逆初始化顺序逐项尝试并收集；拒绝有外部消费者的提供者，不停复用实例或外部消费者；可重试，历史淘汰返回 UnknownInstance | 通过 |
| M13 `PackageLoadReport::is_success` 与 registered/failures | 只表示本次逐项登记是否均成功，不保证计划/启动成功；结果是拥有的观察值，不回写管理器状态 | 通过 |
| M14 `StopReport::is_success` 与 results / `InstanceStopResult` | 只表示每次 stop 尝试的返回值；Ended 的成功不抹除旧 Faulted，失败不必意味着 Store 未释放；必须结合内核快照诊断 | 通过 |
| M15 `ManagementError` / `PackageLoadFailure` | IO 路径/来源、非普通文件、超限、UTF-8、配置、重复/缺包、旧实例状态、非法目标与原 Assembly/Kernel 错误保持区分；TooLarge.actual 是 limit+1 前缀，不伪称全文件长度 | 通过 |
| M16 `Kernel::component_size_limit`（crate 内） | 只读现有不可变 Limits，避免管理层复制一份可能漂移的组件额度；不新增运行态或公共配置协议 | 通过 |

### 跨接口核对

- **身份链**：清单 id/version → 目录登记键 → 配置精确引用 → ArtifactId → starts 名称/返回 ID → 回执新 ID；不以目录名猜插件，不以实例名代替包身份，旧回执不会跟随同名新实例。
- **授权链**：packages 只是来源；instances/allow_existing 才构成装配候选。包声明不能自行启用或授予 OS 权限，非法显式目标不回退。
- **状态入口**：登记只增制品，计划无运行态变化，启动/故障/回滚/停止仍只通过现有内核；可变 Kernel 入口不形成第二套权威状态。
- **取消与 Drop**：未轮询便捷 future 没有工作；已提交工作由 Kernel 持有。启用 future 丢弃后可以继续驱动并从快照恢复；停止 future 丢弃后尚未提交的剩余 stop 不会自动补发，持回执可重试。
- **停止结果**：按本批所有权而非“现在没人引用就顺便停”决定范围；部分失败如实报告，不把全局清理完成、已结束、清理无错误三件事混为一谈。

## 实际验证

主代理在测试代理退出后独立运行，以下全部退出 0：

| 命令 | 结果 |
| --- | --- |
| `cargo test --workspace --locked -j2` | 5 单元、84 集成、1 SDK 生成 doctest 通过，无失败/忽略 |
| `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings` | 通过 |
| `cargo fmt --all --check` | 通过；环境已有 nightly 专属/弃用 rustfmt 配置警告 |
| `cargo fmt --manifest-path examples/plugins/Cargo.toml --all --check` | 通过，同上 |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2` | 通过 |
| `cargo +1.97.1 check --workspace --all-targets --locked -j2 --target-dir target/msrv-check` | 声明 MSRV 实际编译通过 |
| 独立插件 `cargo build ... --target wasm32-unknown-unknown --locked -j2` | 通过 |
| 独立插件 Wasm 目标全 targets Clippy `-D warnings` | 通过 |
| README 的两份目录包 componentize 与清单复制命令 | 通过；没有使用测试夹具 |
| `cargo run --locked -j2 --example interaction -- examples/runtime.toml welcome example:greeter greet Ada` | 输出 `Hello, ADA!` |
| minimal 的 componentize 及运行命令 | 输出 `HELLO` |

完整日志前缀：`/tmp/kernel-management-final-`。测试总数为既有 66 集成加新增 18 管理测试；原 6 项 library_examples 的入口迁移不重复计算。

### 行为证据与纠正

- 真 forward 组件调用提供者 record，提供者日志和计数发生变化，不以本地 echo 回显冒充互调。
- init-fail / init-trap 可登记和规划，但启用才失败；未轮询 enable 无实例。
- 同一身份不同目录拒绝覆盖、不同包版本并存；磁盘两文件替换后原登记仍能执行原行为。
- 真实旧提供者在新批停止后仍 Running 且能接收调用；此时已没有该批消费者，不能靠 HasConsumers 偶然挡住错误停止来假通过。
- 共享旧提供者的 init-record 以及失败批回滚有日志证据；逆初始化停止输出 B、A；外部消费者造成局部 HasConsumers，外部实例未被级联关闭，停外部实例后原回执可重试。
- 同一个真实 interaction 二进制在无关工作目录，用相对配置文件和两套实例名/绑定策略均成功，独立 guest 来自本次构建的隔离目录。
- 初稿错误地认为 init-fail 候选会在装配时被排除，已纠正为显式选择；静态声明相同的两个授权候选仍应歧义，产品没有为测试改成试启动选择。
- 测试不修改全进程 cwd、不解析私有 ID 的 Debug，不默认依赖 Unix symlink 或 mkfifo；Unix 专属特殊文件测试明确门控。绝对路径不写死 /tmp。

## 限制与未验证

- 仅 Linux 实际运行；没有 Windows/macOS 执行证据、性能或 CPU 基准。
- 同步包 IO/组件编译不受 guest fuel 限制。限长读取不是宿主总分配、编译 CPU/内存或强实时 IO 的硬上限。
- 信任宿主配置与稳定本地路径；没有包签名/哈希绑定、两文件原子快照、竞态替换防护或文件系统沙箱。声明本身不证明业务实现履约。
- 没有目录扫描/监听、归档、下载安装、持久化数据库、包卸载/刷新、热替换、运行实例重绑定或自动撤权。
- 没有本轮专门的 core start 实例化副作用探针、包注册制品额度耗尽、optional 配置变体、停止便捷 future 中途丢弃、管理器本身 Drop 的新增用例；相关基础内核测试不冒充这些新组合均已测。
- 便捷 enable/stop 会推进其他内核已排队工作。需要自定义准入、驱动、取消和异常恢复时应使用 plan 加低层 Kernel/Operation；Drop 不能代替显式 stop。
- 停止释放 Store，不卸载编译制品；长驻管理器仍受 Kernel 的 max_artifacts 限制。

## 版本交付

仅整理本轮在工作 change `vssqmlso` 内的变更，父提交保持 `e82fe719`；最终 commit ID 由交付消息汇报。未推送、未修改远端或父层依赖历史。
