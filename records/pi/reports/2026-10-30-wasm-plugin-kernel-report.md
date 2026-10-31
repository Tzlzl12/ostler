# Wasm 插件小核第一版完成报告

- 任务日期：2026-10-30；最终复核：2026-10-31。
- 状态：本轮授权的最小真实组件链路已实现，以下验证通过；不代表研究记录中的全部未来协议已实现。
- 分工：主代理亲写全部产品、框架、WIT、SDK、CLI 和工程配置；独立子代理编写全部测试、guest 夹具与测试构建支持。主代理复核断言并亲自复跑验证。

## 实现内容与文件

| 归属 | 文件 | 内容 |
| --- | --- | --- |
| 工程 | `Cargo.toml`、`Cargo.lock`、`.gitignore` | 宿主与 SDK workspace；锁定依赖；忽略宿主和夹具构建产物 |
| 固定协议与作者接口 | `wit/plugin.wit`、`sdk/Cargo.toml`、`sdk/src/lib.rs` | WIT capability resource、通用调用、Rust Plugin trait、Client 与导出宏 |
| 声明与公共契约 | `src/lib.rs`、`src/manifest.rs`、`src/error.rs`、`src/operation.rs` | 精确版本、显式绑定、结构化错误、宿主持有操作与排队取消 |
| 实例与生命周期 | `src/kernel.rs`、`src/kernel/lifecycle.rs` | 身份／代际、依赖计划、批内 Ready／整批提交、FIFO、嵌套准入、停止预约与失败收尾 |
| Wasmtime 适配 | `src/runtime.rs` | 每实例 Store、生成绑定、ResourceTable、fuel 让出及执行限额 |
| 应用入口与说明 | `src/main.rs`、`README.md` | 单组件 CLI、嵌入方式、代码归属和限制说明 |
| 独立测试 | `tests/calls.rs`、`tests/lifecycle.rs`、`tests/planning.rs`、`tests/cli.rs`、`tests/support/mod.rs`、`tests/fixture/` | 独立 Rust guest 编译、真实 component 装配及行为验收 |

没有为通过验证在产品中加入 echo、计数器或测试 gate。SDK 与宿主之间不传 Rust vtable，也不要求宿主理解新业务载荷。

## 重点接口复核清单

本轮聚焦已实现 profile 的生命周期／准入／资源所有权，不是完整安全审计。制品由 Kernel 保留，实例由实例表和 Store 持有，操作由 work 集合／请求队列持有，Operation 仅观察结果，WIT 资源只代理声明绑定。以下项已按实现及相关用例复核；未执行的边界仍见末节。

| 编号／接口（归属） | 核对结论与调用方义务 |
| --- | --- |
| A01 `Kernel::new`（kernel） | 捕获限额并建 Engine；拒绝无效执行预算，不因外部 Limits 后续修改而改变 |
| A02 `Manifest::parse`（manifest） | 解析并验证声明；调用方另行限制文本输入大小 |
| A03 `InstanceSpec::new`／`bind`（manifest） | 仅建配置／设置别名选择；真正解析、兼容和环检查在 activate 执行时发生 |
| A04 `Kernel::install`（kernel／runtime） | 同步校验编译，不执行 guest；错误不注册制品；不是原生缓存反序列化入口 |
| A05 `Kernel::activate`（lifecycle） | 入队后拓扑初始化、一次发布；失败收尾本批，不回滚外部业务效果；ID 按输入顺序返回 |
| A06 `Kernel::capability`（kernel） | 仅向宿主取得 Running 实例的声明能力；不允许新代际接替旧句柄 |
| A07 `Kernel::submit`（kernel） | 大小、身份、状态及容量检查后排 FIFO；已准入不等于已执行或必成功 |
| A08 `Kernel::stop`（lifecycle） | 先拒绝活消费者；执行时关闸、drain、保留依赖并清理；重复 Ended 成功不抹除 Faulted 记录 |
| A09 `snapshot`／`instances`（kernel） | 只读诊断副本，不推进取消；in_flight 计导出调用而非实例化；历史可淘汰 |
| A10 `poll`／`drive`（kernel） | 仅应用驱动执行；Ready 表示当前工作排空，不表示所有实例已停止 |
| A11 `Operation::cancel`／`wait`（operation） | 前者只撤未开始工作，后者观察结果且依赖持续驱动；Drop 观察者不是取消 |
| A12 `Plugin::{init,call,stop}`／`register_plugin!`（SDK） | 作者生命周期桥接；预期失败返回 typed error，trap 后不再次进入坏 guest |
| A13 `Client::resolve`／`call`（SDK／runtime） | 仅声明别名可解析；使用不可伪造资源，trusted chain、预算和截止时间由宿主传播 |

跨接口核对：只有生命周期提交进入 Running；停止或 trap 进入 Ended 并清理资源计数、绑定、队列和历史；查询不承担这些状态迁移。句柄 ID 始终是捕获的实例身份，不能替代当前状态检查；ABI 匹配也不能替代清单业务版本。保留直接类型化配置和受控 facade，不引入新旧双轨或额外后端框架。

## 验证结果

主代理在最终源码上执行：

| 命令 | 结果 |
| --- | --- |
| `cargo test --workspace --locked -j2` | 通过：35 个集成测试（calls 19、cli 1、lifecycle 10、planning 5）及 1 个生成 SDK 文档测试；无失败、无忽略 |
| `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings` | 通过 |
| `cargo fmt --all --check` | 通过 |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2` | 通过 |
| `cargo +1.97.1 check --workspace --locked -j2 --target-dir target/msrv-check` | 通过；核对最低 Rust 版本系列 |

测试确实通过独立 `wasm32-unknown-unknown` guest、wit-component 和 Wasmtime 执行，不是本机 Rust 假插件。夹具子 Cargo 同样使用 `--locked` 和两个编译任务；文件锁复用标准库，组件仅做进程内缓存，跨运行仍由 Cargo 校验输入。格式检查存在环境继承配置的提示：stable Rustfmt 忽略若干 nightly 选项及一个弃用键；退出状态为 0，未修改上级配置。

已复核的重要行为：

- 跨组件调用以提供者只读日志证明；未声明 resolve 不能访问第三方。
- 首次 drive 前同时排好的 FIFO、QueueFull、取消容量回收、在途不占等待容量、Busy 和独立 fuel 耗尽。
- 丢弃观察者／drive 等待不丢工作；已开始取消不冒充硬取消；Kernel 销毁报告 DriverDropped。
- 失败批次的 A→Ready B→旧 S 清理顺序恰好一次，旧 S 保持可用；停止预约不破坏在途依赖调用。
- trap 隔离、stop 业务错误的 Faulted 终态、句柄释放、同制品实例状态独立、历史淘汰及旧代际拒绝。
- 组件 ABI／大小、实例／句柄／累计委托额度、消息／应用错误载荷、清单校验、可选绑定及依赖环。
- CLI 正常响应和非法能力失败。

联调时退回了直接回显冒充互调、未并发排队冒充 FIFO 的断言；也确认“重复 cleanup”报告来自可写观察方法的计数错误，没有为迁就错误测试修改产品。

## 遗留边界

- 本版不实现 WASI IO、事件／hook、通用任务、插件市场、在线撤权、制品卸载或热升级；SDK 对外发布流程和跨平台运行尚未验收。本地 SDK 构建与组件打包示例见后续追加节。
- `call_timeout` 是边界检查的软截止时间，不是实时抢占；已开始工作不支持硬取消，也不承诺副作用回滚。
- 声明 DAG 且无反向回调通道，A→B→A 在启动前被 Cycle 拒绝；Reentrant 检查保留，但没有伪称完成其动态路径测试。
- 实例化 core start trap、非零 nested 截止时间、Busy 重试累计扣额及线性内存增长失败，尚无独立验收用例。
- `memory_bytes` 按单块线性内存限制；编译期 CPU／内存、绑定 lift 预分配和整个进程总内存没有硬上限保证。清单大小与管理命令入口节流仍归宿主应用负责。
- stdout 保留原始业务字节，不做终端控制序列过滤；stderr 诊断转义控制字符。

以上限制未通过削弱测试或增加模拟后端掩盖。讨论依据与本轮收敛见 `records/pi/discussions/2026-10-30-wasm-plugin-kernel.md` 第 10、11 节。

## 库使用示例补齐（2026-10-31）

### 实现与归属

按用户确认沿用本报告。主代理编写所有示例／guest／文档；子代理编写 `tests/library_examples.rs`，主代理复核并复跑。核心与 SDK 公共 API、现有 CLI 和原有测试未改动。

- `examples/minimal.rs`：真实组件安装 → 激活 → 应用驱动 → 调用 → 显式停止。
- `examples/interaction.rs`：消费者优先的输入批次、greeter → uppercase 显式绑定和互调，逆依赖尝试清理。
- `examples/componentize.rs`：两个路径参数，复用已有 wit-component 进行 core module → component 编码。
- `examples/plugins/{uppercase,greeter}/`：两个独立 SDK cdylib 及清单；guest workspace 和 `Cargo.lock` 位于 `examples/plugins/`。
- `examples/README.md`、根 `README.md`：从零构建、打包、运行命令、UTF-8 业务约定和默认／自定义组件目录。
- 根 `Cargo.toml` 显式排除 guest workspace，`.gitignore` 忽略其 target；宿主依赖没有新增。

入口复核：minimal／interaction 只读本地文件并调用公共库，调用失败仍先尝试停止；componentize 只编码本地构建输出，不执行插件，成功才写入输出。示例业务与 SDK 使用代码留在 examples/plugins，未进入内核；SDK 本身仍归属 sdk/。

### 本次验证

主代理实际执行文档的独立 guest `--locked -j2` 构建及两次 componentize，默认目录下 `minimal` 输出 `HELLO`，`interaction` 输出 `Hello, ADA!`。两个宿主侧程序均正常退出。

| 命令 | 结果 |
| --- | --- |
| `cargo test --workspace --locked -j2` | 通过：41 个集成测试，1 个生成 SDK 文档测试；无失败、无忽略 |
| `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings` | 通过 |
| `cargo fmt --all --check` | 通过 |
| `cargo fmt --manifest-path examples/plugins/Cargo.toml --all --check` | 通过 |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2` | 通过 |
| `cargo +1.97.1 check --workspace --examples --locked -j2 --target-dir target/msrv-check` | 通过：宿主 workspace 和示例 |
| `cargo clippy --manifest-path examples/plugins/Cargo.toml --target wasm32-unknown-unknown --target-dir examples/plugins/target --workspace --all-targets --locked -j2 -- -D warnings` | 通过：独立 Wasm guest |

新增 6 个测试：隔离目录中的真实示例 stdout、componentize 参数／坏模块／目录输出失败、Unicode 大写及非法 UTF-8／未知方法、缺少必需绑定和零嵌套预算因果反例、请求失败后按依赖停止与资源归零、greeter 未知方法的业务错误。构建不使用 tests/fixture，也不依赖主代理预先生成的默认路径组件。

### 限制

- 本次在 Linux 实测；二进制后缀处理已使用标准库 EXE_SUFFIX，但未在 Windows 实跑。
- 进程级 smoke 覆盖正常路径；失败请求后的资源释放用公共 API 回归验证，示例自身的错误分支另经源码复核，没有声称完成进程级故障注入。
- componentize 是可信本地构建工具，输出可覆盖，不提供生产分发的输入硬配额或签名；业务 stdout 的安全边界沿用原报告。
- 示例只补齐库的学习入口，不改变上文原型运行时、取消及未验证路径的边界。
