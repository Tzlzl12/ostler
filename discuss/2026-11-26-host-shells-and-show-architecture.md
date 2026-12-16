# 上层宿主架构与五端入口抽象：三方共创设计稿

日期：2026-11-26  
参与者：用户、总指挥、Codex（Astra）  
状态：**1A（发现 + `commands.toml` + `kernel tools`）已通过工作区门禁并提交，1B（`kernel run` 单次 `text` / `--interactive`）待裁判验收测试**

---

## 一、用户的三条原始构想（讨论起点）

1. **内核与工具职责切分**：`ostler` 这个库只负责提供核心运行时功能；至于**惰性加载、设置加载目录、工具配置文件**这些能力，完全交给上层（CLI / 宿主工具层）。
2. **五种展现/入口形态抽象**：将顶层交互形态抽象为显示/入口层，目前涵盖 **`gui`、`tui`、`可交互终端（interactive）`、`text`、`server`（命令行工具/服务）** 五种形态。
3. **各形态的明确分工**：
   - `gui`、`tui`：为了人类可视化操作方便；
   - `可交互终端`：因为有些命令或参数不好记、人为手敲不方便处理，需要交互式引导；
   - `text`：确定性的纯文本/结构化输出，专门方便 **AI Agent**（及脚本管道）处理。

---

## 二、总指挥 × Codex 技术收敛：立得住的三层架构模型

结合现有源码契约与 Codex 的代码级复核，上面三条构想可以收敛为一套**不改动 `crates/ostler` 内核、边界清晰的三层架构**：

### 1. 第一层：底层运行时引擎（`crates/ostler`，职责冻结）
- **保留现有原语不动**：保留 [`Kernel`](../crates/ostler/src/kernel/mod.rs)、显式装配输入 [`RuntimeConfig`](../crates/ostler/src/config/mod.rs#L32)、行为授权 [`BehaviorPolicy`](../crates/ostler/src/policy.rs#L41) 以及声明快照 [`PackageRef` / `PluginCollection`](../crates/ostler/src/package/collection.rs#L140)。
- **明确不做的事**：工具配置文件（如全局/工作区插件搜索目录合并规则）、目录扫描发现、命令参数引导描述、以及界面展示渲染，全部放在上层，不再塞入 `crates/ostler`。

### 2. 第二层：无界面的共享宿主编排层（`Host Core`）
为避免 `gui`、`tui`、`server` 反过来依赖命令行参数解析包，在 `crates/ostler` 之上建立与具体终端/窗口解耦的**共享宿主层**（初期可先在 `crates/cli` 内作为零 `clap`/零终端 IO 依赖的独立模块演进，首条调用链稳定后视需要提取为 `crates/host`），统一承担三件事：

1. **工具配置与包发现**：
   - 解析工具级配置（如全局/项目级插件目录与集合索引列表），按需通过 `PackageRef::read` 或 `PluginCollection::read` 建立“可用插件 → 能力 → 命令”目录表，**发现阶段绝不预读或预编译 `.wasm`**。
   - 工具配置中的目录与实例名仅作为请求输入，实际加载与复用仍由宿主构造的 `BehaviorPolicy` 显式授权。
2. **单次与常驻统一的双路径惰性调度**：
   - **单次批处理路径（服务无 daemon 的 `text`）**：从目录表选定调用目标作为唯一装配根，将发现的包保留为候选 → `assemble`（保留装配器对版本、依赖与多候选歧义的裁决）→ `prepare_activation`（仅读取编译被选中的依赖闭包）→ 驱动调用 → `stop_batch` 逆序停止。目标筛选只决定根，不能顺手排除提供其他能力的依赖包。
   - **常驻增量热复用路径（服务 `interactive / tui / gui / server`）**：由独立宿主执行循环独占并串行驱动同一个 `Kernel`（避免同步的 `prepare_activation` 卡住 UI 事件循环）：
     - **已运行目标直接热调用**：若目标实例 `A` 已处于 `Phase::Running`（注意已运行实例不是 [`AssemblyRequest::roots`](../crates/ostler/src/assembly/mod.rs#L342)，见 [`assembly.rs:1246`](../crates/ostler/tests/assembly.rs#L1246)），直接走 [`capability_exact` + `submit`](../crates/ostler/src/kernel/calls.rs#L117)；
     - **未运行目标增量冷启动**：若新调 `C` 依赖已运行的 `B`，宿主先 `grant_existing(b_id)` 再提交 `allow_existing(b_id)`（省略同名 `B` 的冷启动候选以避免重名冲突），仅编译启动 `C` 并绑定到热实例 `B`；
     - **逆序回收**：退出或驱逐时先停消费者再停提供者（遵守 `HasConsumers` 保护），实例停止与 `unload_artifact` 分步处理。
3. **非侵入的可选命令描述（跨越 `&[u8]` 裸字节鸿沟）**：
   - **为什么不直接改 `plugin.toml`**：现有 [`CommandDecl`](../crates/ostler/src/manifest/mod.rs#L31) 使用严格字段校验，且装载会比对 [`plugin.toml` 与 Wasm 内嵌清单一致](../crates/ostler/src/package/collection.rs#L345)。
   - **首期最小可行解法**：先支持**独立的可选旁路命令描述文件**（按包 ID+版本、能力名+版本、方法名匹配，不改动 `ostler` 清单校验）：
     - 描述文件明确：**请求载荷编码**（如 `json` 字段表 / `utf8` / `raw` 二进制）、**各参数名与必填/类型提示**、以及**响应解码/展示方式**；
     - **进入 Guest 前完成校验**：宿主入口在调用 Wasm 之前完成字段组装与校验；未提供描述文件的命令，完整保留 `--data` / `--input-file` / `--stdin` 与逐字节原始输出能力，绝不破坏二进制载荷往返。
     - 待该描述格式经真实命令验证成熟后，再决定是否合入 `kernel-sdk` 宏自动生成。

### 3. 第三层：五种宿主入口（`Host Entry`，避免与装配图的 `roots` 重名混淆）
- **核心边界铁律（总指挥与 Codex 共识）**：
  - **首期采用“先补齐输入 → 单次非交互执行 → 返回结果/下一步建议”的模型，不在 Wasm 调用中途阻塞等待人类输入**。原因：当前 [`wit/plugin.wit`](../wit/plugin.wit#L23) 无中途交互语义，若在 `call` 内挂起等待用户输入，会长期锁死实例独占执行槽，且在 `text`（Agent）与 `server` 模式下存在无人应答风险。即使插件返回“三个后续可选动作”，也是作为本次返回结果的数据交给入口展示，用户选定后再发起下一次调用。
- **五种入口的精确职责切分**：
  1. **`text`（Agent 与自动化优先）**：
     - 纯单向批处理，输出确定性文本或 `--json`（及原始字节直出），并提供机器可读的“可用能力与参数描述查询”供 Agent 发现工具；
     - **严禁阻塞等待终端交互输入**——缺少必填字段（如 JSON `host`）立即返回非零退出码与明确缺参诊断。
  2. **`interactive`（人类免记忆向导 / REPL）**：
     - 与 `text` 共用底层执行请求与结果格式化，但在提交前增加**交互补全器（Prompter）**：缺插件/能力/方法时从已发现目录列菜单选择，缺必填字段时按命令描述逐项提问补齐，收齐后提交与 `text` 完全一致的请求。
  3. **`tui` / `gui`（可视化工作台）**：
     - 各自持有界面事件循环，通过异步通道向后台宿主执行循环发请求、订阅插件目录与实例状态快照，并根据命令描述自动渲染参数表单与结果视图。
  4. **`server`（常驻服务进程）**：
     - 负责网络/本地 IPC 传输与长生命周期 `Kernel` 热实例池管理（后续可支持 `text` 模式可选连接本地 `server` 实现毫秒级免编译热调用）。

---

## 三、用户已拍板的 3 项架构裁决

1. **交互边界已确认**：Wasm 调用执行中途绝不阻塞等待人类输入；所有交互只发生在**调用前补齐目标/参数**，或**调用结束后基于返回结果发起新调用**。
2. **参数说明书方案已确认（结合业界成熟做法收敛）**：
   - 对照业界同类系统——**Extism + XTP Schema**（底层 Wasm 保持纯字节进出，外层用独立 Schema 描述函数入参/出参与类型）与 **Model Context Protocol（MCP）+ MCP Inspector**（每个工具暴露 JSON Schema 形态的 `inputSchema` / 可选 `outputSchema`，同一份 Schema 在 `--cli` 下供 AI Agent 发现与静态校验，在 Inspector UI/TUI 下自动生成表单提问）——两者高度印证了我们的切分：
   - **底层 `ostler` 保持纯字节传输不变，外层采用可选的旁路命令描述文件**，且**不引入笨重的第三方 JSON Schema 校验库**，直接基于工作区已有的 `toml` + `serde_json` 定义简洁的扁平参数契约，并支持导出与 MCP `inputSchema` 同构的 JSON 供 Agent 消费。
3. **第一步起步范围已确认**：先不做 `gui / tui / server`，第一期在 `crates/cli` 内落地**无 UI 耦合的共享宿主模块 + `text`（Agent 确定性模式）+ `interactive`（人类交互补全模式）**最小闭环。

---

## 四、第一期最小闭环契约草案（待 Codex 评审细化）

在现有 `package`、`inspect`、`generate-client`、`call`（显式 `runtime.toml` 入口）**原样保留、零破坏**的前提下，拟定第一期上层工具链路的具体契约如下，请 Codex 审阅并指出边界漏洞或更优收敛方式：

### 1. 工具配置文件（`ToolConfig`）与“加载目录”发现规则
为兑现“设置加载目录 + 惰性加载”，新增工具级配置文件（显式通过 `--tool-config <path>` 指定，首期不读隐式全局环境变量或 `$HOME` 以保证测试确定性与权限清晰）：
```toml
format_version = 1
# 扫描一级子目录：每个含 plugin.toml 的直接子目录作为一个延迟候选 PackageRef::read
plugin_dirs = ["./plugins"]
# 也可显式追加单个包目录或已构建的集合索引（相对路径均相对于该工具配置文件所在目录解析）
packages = ["./extra-plugin"]
collections = ["./dist/plugins.toml"]
```
- **发现边界（安全与限额）**：
  - `plugin_dirs` **只扫描直接子目录（深度 1）**中存在 `plugin.toml` 的目录（不递归扫全盘；跳过无 `plugin.toml` 的普通子目录，但若存在 `plugin.toml` 却语法非法则明确报错，不静默吞错）。
  - 发现阶段仅调用 `PackageRef::read` / `PluginCollection::read`（以及读取可选的旁路 `commands.toml`），**绝不读取或编译任何 `plugin.wasm`**。
  - 构造 `Kernel` 时，对实际参与装配的包目录逐一调用 `BehaviorPolicy::allow_package_directory(...)`，并用 `allow_dependency_start()` 允许装配器按依赖启动候选包。

**实现侧复核**。发现发生在创建 `Kernel` 之前，宿主按显式传入的工具配置确定这次读取的来源。[`BehaviorPolicy`](../crates/ostler/src/policy.rs#L31) 的授权是绝对路径精确匹配，负责约束之后的运行时包加载。直接构造 `AssemblyRequest` 时，[装配器对每个包候选检查 `PackageRef::directory()`](../crates/ostler/src/assembly/mod.rs#L507)，所以应按实际快照目录逐个授权。单独授权集合根对它的子包不生效。集合根的策略检查属于 [`RuntimeConfig::assembly_request`](../crates/ostler/src/config/mod.rs#L124) 那条路径。

- 同一发现来源重复列入可去重。不同来源声明同一个包 ID 和版本时，建议报错并列出来源，尤其是目录包和索引包重叠时，两者的快照携带不同的完整性信息。集合内部已有[重复身份检查](../crates/ostler/src/package/collection.rs#L225)，合并多个来源时由宿主补齐。建议目录表按包 ID、包版本、能力和方法稳定排序。

### 2. 旁路命令说明书（包目录内可选 `commands.toml`）
在不触碰 `plugin.toml` 与 Wasm 内嵌清单严格比对的前提下，允许插件包目录下放置可选的 `commands.toml`（64 KiB 有界普通文件读取）：
```toml
format_version = 1

[capabilities."example:device"]
version = "1.0.0"

[capabilities."example:device".commands.connect]
summary = "Connect to a target device"
input = "json"    # "json" | "utf8" | "bytes"
output = "utf8"   # "json" | "utf8" | "bytes"

[[capabilities."example:device".commands.connect.params]]
name = "host"
kind = "string"   # 首期最小类型集："string" | "integer" | "boolean"
required = true
help = "Device IP or hostname"

[[capabilities."example:device".commands.connect.params]]
name = "port"
kind = "integer"
required = false
default = 8080
help = "TCP port"
```
- **一致性核验**。以实际用于装配的 [`PackageRef::manifest()`](../crates/ostler/src/package/collection.rs#L163) 为准，逐项校验能力、精确版本和方法。目录包读取 `plugin.toml`，集合包的声明来自[索引快照](../crates/ostler/src/package/collection.rs#L234)。例如包目录里的 `plugin.toml` 已更新但索引还停在旧版本，描述文件必须和这次真正采用的索引版本吻合。索引摘要验证组件字节，[不覆盖旁路描述](../crates/ostler/src/package/registry.rs#L205)。
- **与 `input` 编码的约束**：仅 `input = "json"` 允许声明非空 `params`（组装为 JSON object 字节送入插件）；`utf8` 与 `bytes` 不声明 `params`。
- **对 AI Agent 的自省输出**：查询工具列表（如 `--json`）时，自动将 `params` 导出为标准 JSON Schema 对象（`{"type": "object", "properties": {...}, "required": [...]}`），Agent 无需学习私有格式即可直接构造参数。

**实现侧复核**。建议用同一份参数定义做校验、提示和导出。JSON 参数对象只允许已声明的字段，导出时也标记 `additionalProperties: false`。未知或重复参数、错误类型、超出 `i64` 范围的整数都应报错。`default` 只用于未提供的选填项，在读说明书时先核验默认值类型。对 `utf8`、`bytes` 和未描述的命令，目录表可以报告载荷编码或说明书缺失，`input_schema` 只在描述了 JSON 参数对象时提供。

### 3. CLI 新增入口形态（`tools` 自省 + `run` 惰性执行）
为不污染底层 [`kernel call --config`](../crates/cli/src/commands.rs#L92) 的纯粹字节契约，新增两个面向工具配置的子命令（内部共享零 `clap`、零标准流绑定的 `host` 模块）：

1. **`kernel tools --tool-config <path> [--json]`**：
   - 仅执行发现与说明书校验（不启动 `Kernel`、不读 `.wasm`），输出所有可用能力、版本、方法、摘要及参数规格（`--json` 输出机器可读的完整工具与 `input_schema` 列表）。
2. **`kernel run --tool-config <path> ...`**（统一底层请求，分 `text` 与 `interactive` 两种前端模式）：
   - **默认 `text` 模式（Agent 优先，零交互阻塞）**：
     - 目标选择。按能力与方法匹配，允许 `--plugin <package-id>` 缩小范围。实现侧建议增加 `--plugin-version <version>` 与 `--plugin` 配合做精确选择。例如同一包的 `1.0.0` 和 `2.0.0` 都提供同一个方法时，只有包 ID 仍然无法消歧。多个匹配项提示完整身份，向导也按同一个目录表选择。每个候选需要唯一的内部实例名，因为 [`assemble` 在展开依赖前就检查重名](../crates/ostler/src/assembly/mod.rs#L266)，不能直接用可能跨版本重复的包 ID。
     - 参数输入：
       - 对已描述且 `input = "json"` 的命令，支持多次传入 `--arg key=value` 或一次传入 `--json-input <json-object>`。两种输入互斥，也与原始载荷开关互斥。`--arg` 只分割第一个等号，按字段声明解析，字符串 `host=123` 保持为 `"123"`，整数字段 `port=8080` 转为 JSON 数字，布尔值接受 `true` / `false`。参数校验和载荷大小检查在 `prepare_activation` 前完成，缺必填字段退出码为 `1`，不会等候终端输入。
       - 对无描述或 `utf8` / `bytes` 命令：沿用互斥的 `--data` / `--input-file` / `--stdin`（若误传 `--arg` 则明确报错）。
     - 输出呈现：
       - `output = "bytes"` 或无描述命令：**原样逐字节写出 `stdout`**（不加换行，确保非 UTF-8 二进制载荷往返一致）；
       - 对 `output = "utf8"` / `"json"`，校验返回字节符合声明后原样写出。声明不符时返回错误，业务 stdout 为空。实现侧建议首期将 `--json` 限于 `tools` 查询。`run` 的业务输出直接遵循命令声明。
   - **显式 `--interactive` 模式（人类免记忆向导）**：
     - 与 `--stdin` 原始载荷开关互斥；交互提示写 `stderr`（转义控制字符），最终业务输出仍写 `stdout`。
     - 若命令行未传 `--capability` 或 `--method`，自动按发现结果列出编号菜单从输入流读取选择；
     - 若目标命令有 `input = "json"` 参数说明书，使用 `--arg` 时只对未提供的参数提示输入，选填项直接回车取默认值或省略。类型解析失败允许重新输入，EOF 返回错误。实现侧建议把显式 `--json-input` 当作完整输入直接校验。两种模式共用校验和执行路径，任何提示都在装配前结束。成功启动后，即使调用失败也尝试 `stop_batch`，沿用 [`call` 的清理次序](../crates/cli/src/commands.rs#L104)。

### 4. 分步切片与定稿实施契约（先落 Slice 1A，再落 Slice 1B）

采纳 Codex 的全部复核修正与切片建议，将第一期拆分为两个独立验收提交（**Slice 1A：发现 + `commands.toml` + `kernel tools`**；**Slice 1B：`kernel run` 单次 `text` + `--interactive`**）：

#### Slice 1A 精确契约（已落盘裁判测试 [`crates/cli/tests/tools.rs`](../crates/cli/tests/tools.rs)，Codex 不修改 `tests/`）

1. **`ToolConfig` 解析与来源去重/冲突规则**：
   - `#[serde(deny_unknown_fields)]`，64 KiB 普通 UTF-8 文件限长，`format_version = 1`（必填，其他版本报错）；`plugin_dirs`、`packages`、`collections` 均可选默认为空列表，相对路径一律按 `--tool-config` 文件父目录解析并通过 `std::path::absolute` 归一化。
   - `plugin_dirs` 仅扫描深度 1 的直接子项：非目录或无 `plugin.toml`（`symlink_metadata` 为 `NotFound`）的子目录跳过（子目录更深层文件完全忽略）；存在 `plugin.toml` 的子目录调用 `PackageRef::read`，坏清单直接报错。
   - **去重与冲突**：`plugin_dirs` 与 `packages` 中指向同一绝对目录的目录来源去重；`collections` 中指向同一绝对文件路径的索引去重。合并全部来源后，若两个不同来源条目具有相同的 `(manifest.id, manifest.version)`（**含目录包与集合索引包重叠的情况**），必须报错拒绝，不静默择一。
2. **`commands.toml` 校验规则（以 `PackageRef::manifest()` 为权威基准）**：
   - 检查 `package.directory().join("commands.toml")`：不存在则该包全部命令记为未描述（`described = false`）；存在则按 64 KiB 普通 UTF-8 文件 + `#[serde(deny_unknown_fields)]` 解析，`format_version = 1`。
   - 逐项核对 `capabilities.<cap>.version`（SemVer 规范字符串）及 `commands.<method>` 存在于 `PackageRef::manifest().provides` 中（集合包以索引快照中的清单为准，不回读磁盘 `plugin.toml`）。
   - `input` / `output` 取值 `"json" | "utf8" | "bytes"`；仅 `input = "json"` 允许非空 `params`。
   - 每个参数含 `name`（非空且同命令内唯一）、`kind`（`"string" | "integer" | "boolean"`）、可选 `required`（默认 `false`）、可选 `default`、可选 `help`：若提供 `default`，则 `required` 必须为 `false`，且默认值类型严格匹配 `kind`（整数须在 `i64` 范围内）。
3. **`kernel tools --tool-config <path> [--json]` 输出契约**：
   - 排序：按 `(package_id: &str, package_version: &semver::Version, capability: &str, method: &str)` 升序稳定排列。
   - `--json` 向 `stdout` 输出格式化 JSON `{"tools": [...]}`（末尾换行）：
     - 每项固定字段：`package_id`、`package_version`、`capability`、`capability_version`、`method`、`described`、`summary`（`string | null`）、`input`（`string | null`）、`output`（`string | null`）、`input_schema`（仅 `described && input == "json"` 时输出 `{"type": "object", "properties": {...}, "required": [...], "additionalProperties": false}`，其余均为 `null`；属性含 `"type"`、可选 `"description"`、可选 `"default"`）。
   - 省略 `--json` 时向 `stdout` 输出人类可读文本摘要（至少展示包身份、能力、方法及已声明参数名）。
   - 缺 `--tool-config` 退出码为 `2`；运行/校验失败退出码为 `1` 且 `stdout` 为空、`stderr` 转义控制字符。
4. **实施要求（Slice 1A）**：
   - 请 Codex 在 `crates/cli/src/` 下拆出无 `clap`/无标准流耦合的 `host` 模块并接入 `Command::Tools`，通过 `scripts/cargo-safe` 全量 `check`、`test --workspace --all-features --locked`（含新增 [`crates/cli/tests/tools.rs`](../crates/cli/tests/tools.rs) 3 组验收测试）与严格 `clippy --workspace --all-targets --all-features --locked -- -D warnings` 后提交。Slice 1A 收口后立即落盘 Slice 1B（`kernel run`）验收测试。
   - **1A 验收结果**。`9759cb1` 包含实现与原样纳入的裁判测试。工作区 locked check、全目标严格 Clippy 与全量测试均通过。全量测试 274 项通过、0 项失败、1 项忽略。下一步由总指挥落盘 1B 验收测试。
