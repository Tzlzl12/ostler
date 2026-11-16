# 本轮库功能交付完成补记

补记日期：2026-11-16。
性质：事后补记，不代表原实施前已完成记录路径确认；不以本文件日期代替实际实现或提交时间。
讨论与后续：[库开发进度及后续约定恢复](../discussions/2026-11-16-kernel-progress-recovery.md)。

## 已交付内容与提交

| 本地提交 | 交付内容 | 状态与边界 |
| --- | --- | --- |
| `bd700fb4b284` | 普通 inherent 插件导出 | 已有作者入口，不再作为新增功能重复提出 |
| `8edb2fe5601a` | 根据清单生成具名 guest 客户端 | 已有库 API 与 CLI 适配；不等于自动生成业务 codec |
| `396cdec42c52` | 普通导出独立 API 版本及协议演进验证 | 能力协议与插件发布版本分离；trait 版本仍由接口持有 |
| `846ceaf58eec` | 宿主 crate 改名为 ostler | 不改 Kernel 类型、SDK 名称或固定 WIT |
| `80fb63b83c27` | 集合索引、清单先行规划、只准备选中依赖闭包、包来源与制品分离、配置接入 | 已实现；不是首次调用时启动依赖，也不隐式扫描目录或下载插件 |
| `3d902b1287ed` | 固定插件交付包及分阶段宿主示例 | 默认运行使用现有包，不现场构建 guest；保留显式低层入口 |
| `d073fd099a39` | tracing 接入、独立有界 Profiler、逐操作/请求上下文、锁外终结、CLI 与示例日志配置 | 初次提交漏选了嵌套调用接入；不能把当时工作区测试视为该提交单独验收 |
| `7108aebc1a81` | DEBUG 阶段被过滤时保留延迟激活的提交上下文 | 回归覆盖不同 subscriber、跨线程推进及初始化故障 WARN |
| `a943442004f2` | CLI/示例拒绝过滤指令首尾空白，避开上游 Unicode 字节切片 panic | 未升级依赖；空值/未设置仍为 off；不吞初始化错误 |
| `23cd832e9ae2` | 补交 `src/component.rs` 中的 `nested_call` 接入 | 此提交完成 tracing 交付边界，并通过不含工作区未提交改动的隔离验收 |
| `8fc106898fb3` | 六个模块入口迁入各自 `mod.rs`，同步 README 目录约定 | 六处 Rust 文件内容未变；不改变模块名、可见性或公共 API |

## 主要涉及文件

- 加载与规划：`src/package/collection.rs`、`src/package/registry.rs`、`src/assembly/`、`src/config/`，及固定包、示例和对应集成测试。
- 作者接口与客户端：`sdk/`、`src/client_generation.rs` 及相应协议演进、作者侧编译和生成器验证。
- 观测：`src/observation.rs`、`src/profiler.rs`、`src/component.rs`、`src/kernel/{calls,state,lifecycle}.rs`，及配置、装配、包处理的阶段调用点。
- 宿主日志：`cli/src/logging.rs`、`cli/src/main.rs`、`examples/support/logging.rs`、交互与 Profiler 示例。
- 观测回归：`tests/tracing.rs`、`tests/profiler.rs`、`src/kernel/tests.rs`、`cli/tests/logging.rs`、`tests/library_examples.rs`。
- 目录迁移：`src/{assembly,config,kernel,limits,manifest,package}/mod.rs`；README 的路径和归属说明已同步。

## 已观察到的验证

以下是此前实际运行结果的补记，本次记录修复未重新运行 Cargo，也不把重复运行相加成独立覆盖数。

1. 两项 tracing 边界修复：tracing 9 项、Profiler 12 项、CLI 日志 5 项及示例进程回归 1 项通过；1 项既有手动性能实验忽略。示例回归实际启动 interaction 和 profiler 两个程序。
2. Unicode 原始崩溃输入 `RUST_LOG=" é=debug"`：修复前 CLI 退出 101，panic 位于 tracing-subscriber 0.3.23 的 UTF-8 切片；修复后退出 1、stdout 为空，并输出明确过滤器错误。逗号后空白和 Unicode 空白也有回归覆盖。
3. `23cd832e9ae2` 隔离验收：从该已提交版本创建干净 jj 工作区，没有带入模块迁移或文档 UI 改动。复用编译缓存，不复用未提交源码；62 项相关测试通过，1 项既有手动实验忽略：
   - 核心单元测试 27 项；命令依赖集成测试 8 项；Profiler 12 项；tracing 9 项。
   - CLI 日志 5 项；示例日志进程回归 1 项。
   - 隔离运行 interaction 的 stdout 为 `Hello, ADA!`；nested_call 日志显示 greeter 根调用到 uppercase 提供者的关联及真实被调用实例。
   - 临时 jj 工作区已注销并删除，共享 Cargo 缓存保留。
4. 六处目录迁移：`scripts/cargo-safe check --locked --offline --workspace --all-targets --all-features` 通过；`scripts/cargo-safe test --locked --offline -p ostler --all-features --lib -- --nocapture` 的 31 项测试通过。

更早提交说明中的 165/215 项验证属于相应历史交付说明，不代表本次重跑、完整 workspace 测试或独立提交验收。README 中 tracing 成本数据是一次 debug 纯装配实验，不是接入前后的性能回归基线。

## 遗留与排除项

- 原先没有及时落盘讨论和完成报告，本文件仅补事实，不能追认不存在的事前路径确认。
- 库后续工作的真实状态和原始约定集中见配套讨论补记及待办索引，不再从旧索引推断“只有两个待办”。
- 文档界面改动是另一项工作，未混入上述库交付；本次不处理其样式、导航或提交。
- 本次操作未推送或发布；不额外推断较早历史提交的远端状态。

## 本次记录修复校验

本次新增配套讨论与完成补记，更新发展方向的状态指针、待办索引及 002 的交付状态，共 5 个记录文件。校验 15 个本地链接均存在、11 个提交引用均能解析，结果通过。没有修改库源码或重跑 Cargo；上面的测试结果均标明为此前已观察结果，不伪装成本次新验证。

## 2026-11-17 原清单定位补充

本报告只汇总交付与验证，不代替完整后续建议。现已找到本聊天原消息 `5989408c` 的三组十五项清单，见[原清单归档](../discussions/2026-11-17-library-improvement-list.md)。此前配套讨论中“日志之前原话不可见”的判断错误，已作具名日期更正；用户不需要重新提供这些内容。原建议的条目与顺序保留，完成状态与实施授权另行核对。
