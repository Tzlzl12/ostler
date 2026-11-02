# 程序配置与文件输入边界

日期：2026-11-01
状态：首轮六项参数与后续行为策略重整均已完成独立验收（后续完成于 2026-11-03）。前六节保留首轮历史，当前接口以末节及完成报告增补为准。

## 背景与授权

- 程序定义能力、机制、默认值、校验、生效规则和最终控制权；文件表达程序允许的选择与参数。不按底层/高层机械划分。
- 本轮开放文件运行选项：实例额度、每实例 root 队列容量、软调用期限、消息大小、每线性内存上限、历史诊断保留数。不是直接将整个 Limits 反序列化。
- 主代理编写产品/示例/文档，子代理先协商契约再独占测试与夹具；主代理复核并独立运行最终验证。
- 起点为干净 jj change nrruytov，父提交 0bfa2d208fb8；不修改既有祖先、不推送。

## 值的职责与关键语义

| 概念 | 含义和所有者 |
| --- | --- |
| Limits | 程序提供的有效运行选项；原始构造路径保留，Kernel 保存核准后的拥有值 |
| LimitOverrides | 文件中的六项可选请求；缺省为 None，显式零不等于缺省 |
| LimitAllowance | 程序对文件覆盖的逐项许可与最大值，不可由本库文件反序列化；None 禁止该项覆盖 |
| RuntimeConfig | 可选输入文档，新增 limits 段；不是运行 owner，不保存 Kernel |
| 配置文件路径 | 宿主选择的输入来源；read(path) 显式 IO，Kernel::new 不读文件、不保存此路径 |

- 同一文件请求即使恰等于默认值，也需要明确许可；不自动把所有默认值变成许可。
- 许可是**文件覆盖值**的最大值，不是再次约束可信程序 defaults 的全局硬上限。未请求字段保持 defaults，即便 defaults 大于该项文件许可；不夹紧、不偷偷降低程序默认值。
- 已授权请求超过许可时报结构化错误；没有许可时报不同错误。有效值先验证、许可后核准，任一失败不修改三个输入。
- 只开放六项，其他八项保持程序默认值；特别不开放 fuel_yield_interval、fuel、嵌套/委托预算、制品/组件额度等参数。
- 单位：数量均为 usize，消息/内存为字节；文件期限为 call_timeout_ms（u64 毫秒），程序侧期限和许可用 Duration。省略保留默认 Duration 的亚毫秒精度。
- 四个正值项：max_instances、queue_capacity、max_payload_bytes、memory_bytes；max_history=0 表示不保留终止历史，call_timeout_ms=0 表示 root 期限立即到达，不代表无限等待。
- Duration::from_millis(u64) 可表示所有 u64 毫秒，不是会溢出的转换。TOML 数值/类型越界由现有反序列化拒绝；原 submit 的 Instant::checked_add 继续在需要构造截止时间时检查时钟范围，不伪称任意 Duration 都可用作 Instant 增量。
- 内存是每线性内存上限，不是整个 Store、插件或宿主进程的总内存保障；软 deadline、lift 后消息检查等既有边界不变。

## 实现与输入流程

1. 保留现有 serde/toml、thiserror、Duration，无新增依赖或执行器。
2. 在现有 config 归属下增加资源输入/核准子模块，定义两种不同角色的值类型；它们不持 Kernel、不建立生命周期或注册表。
3. RuntimeConfig 增加可选 limits 段和 resolve_limits(&Limits, &LimitAllowance) -> Result<Limits, ManagementError>；可不使用任何文件而直接 Kernel::new(Limits)。
4. parse/read 检查文本及已知值合法性，不核准宿主许可、不创建 Engine、不登记/启用。resolve 只处理资源输入，不要求根、包存在或有效装配；公开字段被修改后仍重新验证。
5. 抽取 Limits 的 crate 内无副作用 validate，Kernel::new 与 resolve 使用同一规则，保持既有零值语义。修正文案，不扩大校验范围。
6. assembly_request/assemble/enable 不暗中应用文件 limits；已有 Kernel 不因文档的资源请求被改变。资源先核准，再构造新 Kernel。
7. interaction 由代码指定默认/许可，文件填写请求，先 resolve 后 new；登记、装配、停止流程保留。示例与 README 给出代码/文件的配合，不预置自动搜索、环境变量展开、多文件覆盖或重载。

## 独立测试契约

只读测试审查已由 impl-high 完成，以下仍是待执行矩阵：

- 无表/空表、省略/显式零、六项成功覆盖、非开放字段完整保留、亚毫秒默认期限保真。
- 无许可（含请求等于默认值）、等于许可、超过许可、低于默认的请求、程序默认大于文件许可但该项省略。
- 四项非法零、负数/浮点/字符串/未知字段及文本整数越界；解析与公开字段修改两条入口分别验证。
- 全流程不修改 defaults、许可或文档；失败不读盘/分配运行 ID/执行 guest；资源解析不依赖装配，装配不应用资源。
- 使用核准返回值而非手写等价 Limits，真实组件验证队列、实例数、消息、零 deadline、历史淘汰；内存增长必须实际 memory.grow，不能仅检查字段就声称强制已验证。
- 现有装配/管理/独立示例及全库回归保留，检查 Clippy、fmt、rustdoc、MSRV。

完成报告：records/pi/reports/2026-11-01-configuration-boundaries-report.md。

## 实际验收

- 两类输入值区分文件请求与程序许可；显式读取 → 核准 → new → 按需登记/装配，未新增运行包装或文件自动应用。
- 子代理新增 16 项配置测试和 1 项真实示例子进程测试；旧管理用例仅补缺省字段，旧行为断言保留。
- 主代理独立验证 5 单元、104 集成、1 SDK doctest，全 targets Clippy、fmt、rustdoc、Rust 1.97.1 检查均通过；fixture 的 wasm32 Clippy 和独立 guest 重建/Clippy 通过。
- 真实内存增长以同组件同请求的文件 8MiB 成功、4MiB Trap/Ended/Faulted 为证据，不依赖可能截断的诊断文案。实际示例采用新六项文件请求，interaction 输出 Hello, ADA!；minimal 输出 HELLO。
- 核实当前 toml 可无损解析适合目标 usize/u64 的无符号正整数，不假设 i64 是额外硬顶；极大 Duration 的 Instant 可表示性由原提交边界按平台检查。
- 本轮不实施业务参数、热更新、自动搜索或格式迁移；未新增依赖，SDK/WIT/原 CLI/父层历史不变。
- [完成报告](../reports/2026-11-01-configuration-boundaries-report.md) 包含 C01—C09 接口复核、证据、联调修正和未覆盖项；最终整理本地 jj 提交，不推送。

## 2026-11-02：行为策略与统一配置接入

### 已确认范围

- 程序限制库获准执行的行为；文件或宿主原生值表达运行选择与参数。不是禁止 Rust 直接配置参数，也不是把实现机制代码当成程序配置。
- 普通入口使用库默认值，不再强制填写默认参数和逐字段覆盖许可两份表。`LimitAllowance` 保留为可选请求约束；它不是全局资源硬上限。
- 本轮保留既有文件字段及六项参数，不顺带重开配置格式、目录扫描、下载、热更新或业务参数。Kernel 仍是唯一运行资源 owner。
- 继续使用本讨论及对应完成报告；产品、示例、文档由主代理编写，全部测试由测试子代理编写。工作区起点为干净的 tvnknxlo / 8c63d21f，父提交 8794e730。

### 实施契约

1. `BehaviorPolicy` 是不反序列化的程序授权值：配置文件读取、显式包目录加载范围、自动启动非根依赖、Existing 复用。默认拒绝。构造时可授予本 Kernel 现/未来被请求实例的复用行为；具体代际 ID 必须等实例 Running 后由程序调用 `kernel.grant_existing(id)`，不把无法预知的未来 ID 作为构造必填参数。
2. `Kernel::new(Limits)` 保留低层显式宿主调用的既有权限；`with_policy` 捕获初始策略，新 Builder 默认拒绝。策略不由文件更新；唯一追加入口是程序对本 Kernel Running ID 的显式 grant，拒绝跨 Kernel/Ended ID，不沿名称传给新代际。授权集合每次追加先清除非 Running 项，保留量由活实例有界。登记、装配及直接 Existing 激活检查同一策略；清理、驱动及已在途调用不被启动授权阻断。
3. 包目录授权按捕获的绝对路径匹配，不 canonicalize，不增加目录扫描，不承诺 OS 文件沙箱或符号链接隔离。未获准路径在打开包文件前失败；原 OS 符号链接行为保留。
4. `RuntimeConfig::resolve_limits()` 使用库默认值、不要求覆盖许可；`resolve_limits_with(&Limits, Option<&LimitAllowance>)` 服务高级场景。整个策略缺席不同于 `Some(LimitAllowance::default())`，后者仍拒绝所有显式覆盖。省略与显式零、亚毫秒默认期限、八项未开放参数均保留原语义。
5. 临时 `KernelBuilder` 接收一个配置来源（文件，或原生 RuntimeConfig）、行为策略、可选默认限额及覆盖许可。`prepare()` 同步读取/核准/登记/装配，仅提交操作，返回 `(Kernel, Operation<EnabledPlugins>)`；真正 guest 执行仍由宿主驱动。来源冲突报错，不回退默认。空根仅登记并返回已完成的空回执。
6. `Kernel::configure(RuntimeConfig)` 返回宿主持有的启动操作，不驱动、不读取配置文件。先以当前 Limits 为基准核准显式参数，再比较；不同则 `RequiresNewKernel`，在登记前失败。省略字段保留当前值，不误用库默认。
7. 统一配置入口可复用同一绝对目录已登记的编译快照，不重新读取或替换组件；独立 `register` 的重复身份报错规则不变。不同目录重复身份仍报错。已有绑定不重选，旧 ID 仍在执行时重验。
8. 包加载部分失败返回包含成功/失败的报告且不提交激活。已有 Kernel 保留已登记成功项；新建 prepare 失败时释放未运行 guest 的新 Kernel，不把报告中的制品 ID 说成可继续使用。激活失败仍只回滚本批实例。
9. 自动依赖授权只约束装配额外选中的非根新实例；显式提供的整批 specs 不属于自动发现。Existing 不受这个开关代替，须独立授权。

### 验收重点

- 默认配置无需覆盖许可即可生效；可选旧许可边界、零值与精度继续成立。
- 禁止行为在副作用前被拒绝；同一受限策略下高低层不能绕过 Existing 授权。
- 文件和内存来源、部分登记、空根、配置操作的等待丢弃与取消、真实跨组件调用及停止都覆盖。
- 参数不相容先于登记失败；同目录重复配置复用旧编译快照，原 register 仍拒绝重复。
- 最终全量验证及遗留问题写入对应报告；本节不是验证通过声明。

### 2026-11-03 最终复核

- 主代理独立最终运行 5 单元、119 集成及 1 SDK doctest，无失败/忽略；Clippy、根/guest fmt、rustdoc、Rust 1.97.1 all-targets 检查通过。真实示例重建后 interaction 输出 Hello, ADA!，minimal 输出 HELLO。
- 配置操作取消、丢弃观察者继续驱动、加载部分成功后恢复、prepare 不执行 guest、三入口 Existing 拒绝及就绪后精确授权均有真实组件证据；不使用 echo 相等冒充互调。
- 复核纠正了不可用的构造期精确 ID 授权：改为 Kernel::grant_existing。测试覆盖未授权的另一个 Running 实例、跨 Kernel、Ended/已逐出 ID，以及同名新代际不继承许可。
- 源中立参数与可选许可已生效；未借此重做 packages/roots/instances 文档结构，也未增加目录发现、业务参数或自动重载。实现细节、未验证组合和本地提交说明见对应报告增补。
