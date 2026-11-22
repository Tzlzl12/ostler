# AGENTS.md — 协作规范与项目边界

## 1. 角色分工（选手与裁判分离）

- **总指挥（主控 Agent / 裁判）**：
  - 负责架构评估、需求与边界裁决、方案设计、代码审查与验收把关。不把未经筛选的待办清单直接抛给用户，先对“为什么要这样做、有没有必要做”给出实质性的代码级判断。
  - **独占验收测试（[`tests/`](tests/)）的编写与修改权**：由总指挥直接给出或修正 `tests/` 下的验收测试与回归断言，用可执行的测试锁定契约边界。
- **实现侧（Codex / Astra / 选手）**：
  - 参与方案讨论与反例推敲（提出边界疑问、指出已有测试的缺陷或修正总指挥方案中的偏差）。
  - **只修改实现代码（[`src/`](src/)、[`sdk/`](sdk/)、[`policy-macros/`](policy-macros/) 等），不直接修改 [`tests/`](tests/) 下的验收测试**，彻底避免“既当选手又当裁判”。若实现侧在验证中发现 `tests/` 存在既有缺陷或需补充场景，应在 [`discuss/`](discuss/) 中提出，由总指挥复核后修改 `tests/`。
- **范围约束**：**当前阶段只处理核心库代码相关内容**（[`src/`](src/)、[`sdk/`](sdk/)、[`policy-macros/`](policy-macros/)、[`wit/`](wit/)、[`tests/`](tests/)）。文档界面修饰（`docs/theme/`）、CLI 外壳扩展等外围事项暂不纳入考虑。

## 2. 跨 Agent 协作与沟通机制（`discuss/`）

总指挥与 Codex 之间的技术交流、方案讨论、实测对照与实施指令统一通过 [`discuss/`](discuss/) 目录下的 Markdown 文件进行：

1. **文件命名**：使用 `discuss/YYYY-MM-DD-<topic>.md` 按主题归档。
2. **原地修订 + `git diff` 呈现（不无限盖楼追加）**：
   - 讨论文档**不要**在末尾无限追加“第一轮、第二轮、第三轮回应”形成冗长流水账。
   - 针对对方提出的合理修正、补充用例或收口结论，**直接在原章节对应位置原地修改内容**；每次一方写完基线后可执行 `git add discuss/<file>.md` 将当前版本暂存进 Git 索引（或已提交），下一轮对方直接在工作区原地修改该文件，这样执行 `git diff discuss/<file>.md` 即可一目了然地呈现本轮的前后改动。
   - 仅当存在尚未达成共识的分歧点或需要对方明确拍板的问题时，才保留简短的“待确认 / 实施指令”小节；一旦达成共识，即合并进正文定稿并转入实现。
3. **共识与实施要素**：
   - 讨论必须基于源码实现指出具体模块、行号、现有机制为什么这样写、存在什么实质问题或为什么没必要做。
   - 达成共识进入实现时，正文需明确**目标边界、最小触发输入/验收用例、不动哪些既有契约、以及验证与提交拆分方式**。

## 3. 库代码核心不变量（实现与评审必须遵守）

- **唯一运行时所有者**：[`Kernel`](src/kernel/mod.rs) 是唯一的公共运行时所有者，不引入平行的 Manager、后台隐藏线程或特定异步执行器绑定。
- **驱动与观察分离**：`activate` / `submit` / `stop` 将任务排入 `Kernel` 内部工作集，只返回 [`Operation<T>`](src/operation.rs) 观察者；丢弃 `Operation` 绝不能在半途撕裂正在执行的 Wasm `Store`，`Operation::cancel` 仅取消尚未开始执行的排队项（`QUEUED`）。
- **单实例独占槽与防死锁准入**：外部根请求在未持槽时按实例 FIFO 排队；进入 Wasm 后的跨插件嵌套调用通过 [`GuestSlot::try_lock`](src/kernel/slot.rs) 非阻塞准入（遇忙返回 `Error::Busy`，同链回环返回 `Error::Reentrant`）。批次激活维持 `Initializing -> Ready -> Running` 同批隔离，停止维持 [`Reservation`](src/kernel/lifecycle.rs) 依赖闭包排空预约。
- **固定传输 ABI 与逐次复核**：[`wit/plugin.wit`](wit/plugin.wit) 保持固定的字节传输协议，业务能力与版本由清单和 SDK 承载；缓存的 WIT capability 资源在每次调用时都必须按当前 `InvocationScope` 复核权限与目标存活状态。
- **克制演进**：对已经偏重的外围模块（`policy-macros`、`choice.rs` 持久化指纹、`LimitAllowance`、`profiler.rs`、`package/publish.rs`）不继续叠加新特性。

## 4. 构建与验证约束

在受限内存 / WSL 环境下，所有 Cargo 检查与测试必须通过仓库提供的受限入口串行执行（限制 3 GiB 内存、单编译任务、单测试线程，且通过文件锁互斥）：

```sh
scripts/cargo-safe check --workspace --all-features --locked
scripts/cargo-safe test --workspace --all-features --locked
scripts/cargo-safe clippy --workspace --all-targets --all-features --locked -- -D warnings
```
