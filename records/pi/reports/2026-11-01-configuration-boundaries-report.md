# 程序配置与文件输入边界完成报告

日期：2026-11-01
状态：本轮实现、独立测试和主代理最终复核完成；本地提交整理后交付，不推送。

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
