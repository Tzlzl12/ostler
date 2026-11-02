# 程序配置与文件输入边界完成报告

日期：2026-11-01
状态：首轮及后续重整均已完成实现和独立验收；最新重整完成于 2026-11-03，本地提交 ID 见交付消息，不推送。
以下首轮章节保留历史结果；已替换的签名及强制许可表不再是当前用法，当前接口见文末“行为策略与统一接入”增补。

## 实现与职责

遵循已确认原则：程序定义机制、默认值、合法性/生效规则及最终控制权，文件表达允许的选择。不根据底层/高层机械分配，也不把整个 Limits 直接反序列化。

- 文件新增可选 `[limits]`，仅六项：`max_instances`、`queue_capacity`、`call_timeout_ms`、`max_payload_bytes`、`memory_bytes`、`max_history`。
- `LimitOverrides` 表示文件请求，省略为 None；`LimitAllowance` 表示程序逐项许可和请求最大值，默认 None 全部禁止，没有 Deserialize。这是角色和时间单位不同的两种值，不是新运行 owner。
- `RuntimeConfig::resolve_limits(&defaults, &allowed)` 返回核准后的拥有型 Limits，不修改三个输入、不读文件、不查询包或启动。未请求项保留程序默认值，八项未开放参数始终来自 defaults。
- 许可只限制文件请求，不是对可信程序默认值的第二个全局上限；即使 defaults 大于某项文件许可，省略仍保留 defaults。显式值即使等于默认值，也需许可。超过许可或未许可分别报错，不夹紧或回退。
- 四项正值要求维持；诊断保留数 0 与调用期限 0 仍合法，分别表示不留终止历史、root 立即过期。省略不丢失程序默认期限的亚毫秒精度。
- `Limits::validate` 从 new 抽取为 crate 内规则，核准和构造共用；校验范围未扩大，错误文案改为具体字段，不再误称所有限额都必须为正。Limits 新增 Eq/PartialEq 以完整比较值。
- Kernel 仍唯一运行 owner，不持配置路径、不隐式读文件，不增加生命周期、执行器、制品目录或配置合并后台。

## 文件与迁移

- 新增 `src/kernel/management/config/limits.rs`：资源请求、程序许可及核准规则，归属现有输入适配职责。
- 修改 config.rs：新增 limits 字段、资源解析检查、resolve 入口、Default；保持独立装配转换不应用资源。
- 修改 management.rs：重导出值类型及 InvalidLimit / LimitNotAllowed / LimitExceeded 三种结构化错误。
- 修改 kernel.rs / lib.rs：共享校验与公开导出，原始 Kernel::new(Limits) 路径保持。
- 修改 interaction.rs / runtime.toml：程序明确提供默认值及六项许可，文件提供请求，先核准再创建 Kernel；登记、装配、业务调用和停止流程保留。
- 更新根与 examples README：字段单位/零值/默认/错误/时点及未来扩展原则。只需程序化嵌入时不要求文件、许可或路径对象。
- 测试代理新增 tests/configuration.rs（16 项），为共享真实 fixture 加 memory.size/grow 方法；library_examples 新增实际子进程拒绝超许可请求（共 7 项）。management 仅为既有结构体字面量补缺省 limits，原 21 项断言未删改。

产品、示例和记录由主代理编写；全部测试/夹具由子代理编写，主代理复核源码与独立复跑。未新增依赖，Cargo 清单和所有锁文件、SDK/WIT/原 CLI 不变。旧无 `[limits]` 文档仍可用；手工 RuntimeConfig 字面量须补 limits 或使用新 Default。

## 聚焦接口与跨入口复核

| 编号 / 工作项 | 契约、证据与结论 |
| --- | --- |
| C01 Limits::validate / Kernel::new | 核准与构造共享正值/fuel interval规则；保留 history/nested/timeout 零语义。非法程序 defaults 在文件请求核准前返回 Kernel(InvalidLimits)，不会靠覆盖修补坏默认值。全 14 字段正常值和 12 种非法组合有测试。 |
| C02 LimitOverrides 构造、反序列化、validate | 六个 Option 字段，无表/空表为省略；四项非法零在 parse/read 和公开字段修改两条入口重新拒绝。负数、错误类型、封闭/未知字段及目标整数溢出为 ConfigSyntax。 |
| C03 LimitAllowance 默认与字段输入 | 无反序列化路径，默认拒绝；最大值只约束显式文件请求，省略不检查无关许可。Duration 许可保留亚毫秒精度；不添加下限/精确值名单等未确认策略。 |
| C04 RuntimeConfig::parse / read / Default | 保留原文档形状/64KiB/路径语义，新增已知非法请求检查；不批准权限或创建 Kernel。空根仍允许作为文档，资源核准也无需启用根或已有包。 |
| C05 RuntimeConfig::resolve_limits | 先验证程序默认、再请求值、再授权各覆盖、最后共享校验；返回有效值但不保证特定组件能启动或截止时间可由 Instant 表示。完整值比较证明未开放项及省略项保留。 |
| C06 私有 resolve_size / authorize | 显式值必须有许可、与含端点最大值精确比较，不修改/截断；只在局部有效值副本上合并，后续失败也不更改输入。 |
| C07 新错误三个变体 | InvalidLimit 识别非法零字段；LimitNotAllowed 识别未开放字段；LimitExceeded 给出字段、请求、最大值、单位。时间比较/错误以 ns 表示，保留程序许可精度；测试逐项匹配分类与数值，不只匹配文案。 |
| C08 assembly_request / enable / 原始编程路径 | 不暗中应用或要求核准文件资源，已有 Kernel 不因转换文档改变。原装配、回滚和停止等全部用例保留；真实排队证明未被文件 queue 请求偷偷改写。 |
| C09 interaction 与示例读取流 | 宿主选择文件路径，显式 read → 核准 → new → 登记 → 转请求 → enable。资源请求 129 超程序许可 128 时，在缺 roots 的文档上先报资源错误，stdout 无业务输出；静态源码也核对构造在核准后。 |

### 状态入口与值流

- **运行选项权威**：可信程序 defaults + 文件可选请求 + 程序逐项许可 → 纯核准得到新的 Limits → Kernel::new 捕获。没有第二份运行时配置表、文件监听或持续查询文件。
- **来源与权限不混同**：read 只产生值，parse 成功不等于许可；文件不能构造 LimitAllowance 来自我授权。宿主仍可通过自己的可信来源构造程序选项，这不是限制宿主只能写 Rust 常量。
- **装配权威不变**：包路径/静态身份 → 登记 ArtifactId → assembly_request 转代际 ID → 原 assemble/activate。资源核准不走这条状态链，也不让包登记依赖启用。
- **单位与缺省**：五个数量/字节为 usize，文件期限为 u64 毫秒，程序期限为 Duration，比较诊断用 ns；None 与 Some(0) 在整个转换过程保持不同。
- **受控效果**：六项都是 Kernel 创建时确定的策略，分别用于所有实例或请求的既有执行检查；不是每实例 override，不会对运行中实例即时调整。

## 主代理实际验证

以下全部由主代理在测试交接后独立执行，退出 0：

1. `cargo test --workspace --locked -j2`：**5 单元、104 集成、1 SDK 生成 doctest**，无失败或忽略。相对父提交净增 17 个集成测试。
2. workspace all-targets Clippy `-D warnings`。
3. 根 workspace 及独立 guest workspace fmt check。
4. rustdoc `RUSTDOCFLAGS=-D warnings`（workspace/no-deps）。
5. Rust 1.97.1 workspace all-targets check（独立 target-dir）。
6. 测试 fixture 默认 feature 的真实 wasm32 目标 Clippy `-D warnings`。
7. 独立示例 guest wasm32 重建和 all-targets Clippy `-D warnings`；复制清单、重新编码两目录包。
8. 带新增六项文件请求的 interaction 输出 **Hello, ADA!**；重新编码并运行原 minimal 输出 **HELLO**。

共 14 项命令的日志/退出码前缀 `/tmp/kernel-configuration-final-`。环境自带 rustfmt nightly 专属/弃用选项警告仍存在，最终格式检查成功。

### 真实行为证据

- 核准结果而非手写孪生 Limits 创建 Kernel；文件队列 1、实例 1、消息 4 字节分别在真正准入时拒绝第二条排队/第二实例/5字节输入。
- 文件零期限在真实 guest panic/record 调用前拒绝，实例保持 Running，没有把 deadline 当无限等待；不声称直接读取了该零期限实例的 counter。
- 文件历史 1 时，停止两真实实例后第一条历史被逐出，第二条仍可查。
- **内存增长对照**：同 fixture、同初始页数、同 growth 请求，文件 8MiB 可成功增长并观察新页数；文件 4MiB 在 memory.grow Trap，且实例 Ended/Faulted。成功目标超过 4MiB，排除了初始内存限制或仅核对字段的假覆盖，也排除了 ExecutionBudget 分类。
- TOML 1.x 实际支持无损 u64 正整数，2^63 / u64::MAX 的期限可解析，超过目标范围拒绝；Duration::from_millis 不作假溢出校验。实际 Instant 是否容得下极大期限按平台 checked_add 能力严格分支断言，本机并非必然拒绝。

## 联调修正及限制

- 初稿测试误调用不存在的请求 getter、使用不存在的 usize::from(u32)、旧 wasm intrinsic 签名，均由测试代理修复；未为测试扩大发布 API。
- 内存测试初稿依赖错误因果文案，但原运行时诊断截断到 1024 字节可能只保留 backtrace；改用同组件成功/失败对照、精确故障分类及终态，不扩大产品诊断或放宽成任意错误。
- 两轮测试代理达到回合上限后，由后续测试代理收尾；主代理最终读取测试并全库重跑，不把超时或中间绿测当正式交付。
- 只在 Linux 实际运行，未做多平台、并发压力或性能/安全审计。极大时钟值的另一平台分支未实际执行；资源消息响应/嵌套组合、六项同时影响复杂依赖的场景未新增专门用例。serde 序列化输出的专门往返测试、LimitAllowance 无 Deserialize 的编译失败测试未新增。
- 许可目前仅逐项开关与最大值，不提供最小值、精确值名单或权限继承；必须固定的参数可不开放。旧文档无资源表继续合法，但新资源表需要宿主显式核准，单纯装配不会自动应用。
- 内存是每线性内存限制，不覆盖编译/Store/宿主分配；核准不保证组件初始内存能满足或启动成功。沿用软期限、lift 后消息检查、可信路径和无卸载等原型边界。
- 不新增格式版本迁移机制、路径自动发现、环境插值、多文件覆盖、热更新、业务参数或 OS 权限模型。

本轮 change 为 `nrruytov`，最终 commit ID 在交付消息汇报。父层历史与依赖不变；只创建本地提交，不推送。

## 2026-11-03 行为策略与统一接入

### 实现与迁移

- 程序用 `BehaviorPolicy` 限制配置文件读取、包目录加载、自动补充非根依赖及 Existing 复用。默认拒绝，不反序列化；目录授权捕获绝对路径，不 canonicalize，不是 OS 沙箱。
- `RuntimeConfig` 是源中立运行值，可由 Rust/宿主配置系统或可选 TOML 提供。`resolve_limits()` 使用库默认，不强迫附加许可；高级入口改为 `resolve_limits_with(&defaults, Option<&LimitAllowance>)`。整个 None 与 Some(全拒绝) 有意不同。六项参数的合法性、零值、单位、实际执行限制均保留。
- `KernelBuilder` 只是一次性准备输入：一个文件或原生来源、行为策略、可选默认/参数约束；同步 prepare 返回唯一 Kernel 与启动 Operation，不运行 guest、不创建后台执行器。来源冲突报错。
- `Kernel::configure(value)` 为已存在 Kernel 统一核准、登记、装配、提交。省略保留当前 Limits，显式改变全局值在包 IO 前返回 RequiresNewKernel。空根只登记并返回完成的空回执；独立 assembly_request 仍要求根。
- 同一绝对目录复用已登记编译快照，不重读/热替换；独立 register 仍拒绝目录身份重复，不同目录同身份仍错。包加载部分失败不提交激活，返回逐项报告；已有 Kernel 保留成功项，新建 prepare 失败释放临时 Kernel，报告 ID 随之失效。
- `Kernel::grant_existing(id)` 解决构造时未知未来 ID：只有程序能为本 Kernel Running 实例追加精确复用权限，不自动加入请求，不传给同名新代际。也可在构造时授予复用行为。授权集合追加前清理非 Running 项；清理及在途调用不因启动授权被拦截。
- interaction 已迁到 policy → config_file → prepare → drive/wait → call → stop_batch，无逐参数默认/许可硬编码。根及 examples README 已同步。低层 new/install/activate/assemble/enable 保留，不新增 Manager。

文件归属：新增 `management/policy.rs` 与 `management/config/builder.rs`；扩展原 Kernel、装配及配置归属模块，不另建生命周期或长期配置 owner。新增 tests/behavior_policy.rs（15 项），旧 configuration 仅迁移可选许可签名，library_examples 保留非法值拒绝并新增旧示例额度以上的成功对照。未新增依赖，Cargo/锁文件、SDK/WIT、原 CLI 及夹具不变。产品由主代理编写，全部测试由子代理编写，主代理审查并独立复跑。

### 接口与跨操作复核

| 编号 | 契约及证据 |
| --- | --- |
| R01 行为与来源 | 缺许可的文件/目录在目标 IO 前拒绝；RuntimeConfig 不接受行为授权字段。独立 read 是显式宿主 IO，不谎称整个进程受策略沙箱约束。 |
| R02 参数与可选约束 | 六项合法请求无需额外许可；显式 Some(default allowance) 仍逐项拒绝。旧 16 项配置回归保留，包括真实 memory.grow 对照及限额执行。 |
| R03 准备与驱动 | prepare 后无实例，drive 才触发真实 init-fail；不是用假插件验收，也不声称 prepare 没有 IO/编译副作用。 |
| R04 现有 Kernel | 不相容参数早于登记失败；自定义 fuel、实例数、亚毫秒期限在缺省配置后完整保留。 |
| R05 目录快照 | 删除或修改磁盘组件后，同目录 configure 仍使用原快照；register 仍拒绝重复身份。 |
| R06 失败归属 | 已有 Kernel 的 1 成功/1 失败报告保留成功制品，无实例；之后重新 configure 成功并真实 record/count。初始 prepare 失败的 ID 无法跨 Kernel 使用。 |
| R07 自动依赖 | 非根即使显式绑定仍需许可；两个根与低层显式整批不算自动补充。开放后 record/count 证明跨组件委托。 |
| R08 复用授权 | configure/assemble/activate 均拒绝未授权复用；grant 后只允许具体 Running ID，另一个 Running 实例仍拒绝，foreign/Ended/已逐出 ID 拒绝，同名新代际不继承。 |
| R09 操作所有权 | 丢弃 startup 观察者后继续 drive 可运行真实 provider；排队取消返回 Cancelled、无实例，已编译制品保留。 |
| R10 清理及旧入口 | 复用 provider 收到真实 teardown 标记且仍 Running；stop_batch 仅清理本批，原回滚、队列、取消及调度回归通过。 |

### 主代理最终验证

- `cargo test --workspace --locked -j2`：**5 单元、119 集成及 1 SDK doctest**，无失败/忽略（相对父提交新增 15 项集成）。
- all-targets Clippy `-D warnings`、根/独立 guest fmt、rustdoc `-D warnings`、Rust 1.97.1 workspace all-targets check 均通过。
- 独立 guest 的 wasm32 重建及 Clippy 通过；重新编码目录包并按文档运行 interaction 得到 **Hello, ADA!**，minimal 得到 **HELLO**。不依赖测试夹具或旧组件缓存。
- 最新日志为 `/tmp/kernel-behavior-final-*.log`。环境 rustfmt 的 nightly 专属/弃用配置警告仍存在，最终检查退出 0。

### 联调修正及未覆盖边界

- 初稿测试将 roots 写在 [limits] 后，误成非法嵌套字段；仅修测试 TOML 位置，未为错误测试放宽解析器。Clippy 三处临时 clone 改为 from_ref，不删除断言。
- 部分加载恢复测试原先对真实 guest 使用 400μs 墙钟期限，复核改为 5 秒加 400μs，避免把调度抖动变成测试失败；亚毫秒省略精度仍由独立纯配置测试覆盖。修改后主代理再次全库复跑通过。
- 发现构造期精确 ID 授权没有同 Kernel 的正常使用入口，未保留这个无用公开方法；改为就绪后的 host grant，并用真实请求验证，不把低层支持误当可用接口。
- 仅 Linux 实跑；未做多平台、压力/安全审计，未专门测试授权集合容量、Initializing/Stopping 时 grant 的所有分支、多个目录别名指向同一文件、全局 cwd 并发改变。
- 字符串路径授权不是文件系统隔离，授权只追加、不提供动态撤权。低层 new 保留原权限，不构成对同进程 Rust 宿主的安全限制。
- 保留既有 packages/roots/instances 文档结构，并未宣称解决其全部使用成本；未增加目录发现、业务参数、下载、环境插值、多源合并或热重载。后续装配失败可能留下本次已登记制品，取消启动同样不卸载制品；同步编译不受 guest fuel 限制。

本轮只整理工作 change `tvnknxlo`，父提交为 8794e730；不改写此前提交、不推送。
