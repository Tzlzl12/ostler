# Rust 插件契约：第一单元交付报告

日期：2026-11-07

状态：**清单与运行时契约单元已验证；整体作者接口任务尚未完成。**

## 实现与范围

- 能力下按方法声明命令，依赖定义一次，命令引用零到多条本地依赖；能力名不是插件名。版本精确匹配，插件版本独立。
- Manifest 为唯一契约来源，装配、生命周期、目录包、CLI 和示例统一迁移，不保留旧 requires 表或空命令表全部放行的兼容分支。
- 当前授权身份由核实际进入的 Invocation 产生。resolve 与缓存资源调用均按当前能力+方法复核 alias；资源调用还比对原始目标，拒绝跨命令越权。
- 在提交和共同执行入口检查方法。宿主可区分 UnknownCommand；固定 WIT 未变，远端未知方法沿原有通用 Fault 诊断返回。
- 保留初始化/停止访问已声明合法绑定依赖的现有规则，以及根 FIFO、嵌套 Busy、预算和取消行为。没有新增依赖或业务编码/类型描述格式。

## 文件归属

- `src/manifest.rs`、`src/manifest/tests.rs`：模型、精确契约匹配与校验。
- `src/assembly.rs`、`src/kernel/lifecycle.rs`：新模型的绑定与拓扑验证消费者。
- `src/kernel.rs`、`src/runtime.rs`、`src/error.rs`、`src/lib.rs`：命令准入、真实调用作用域、资源逐次授权及公共类型。
- `tests/command_dependencies.rs`、`tests/fixture/`、`tests/support/mod.rs`：8 项真实 Wasm 交互与越权测试、公用夹具。
- 原有相关集成测试、两个示例 plugin.toml、根及 examples README：统一迁移格式和未知方法行为；保留原业务、生命周期及资源断言。

## 验证

- `cargo check --workspace --all-targets --locked -j2`：通过。
- `cargo test --workspace --locked -j2`：164 项通过，0 失败，1 项既有手动性能实验忽略（统计含文档测试）。
- `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings`：通过。
- `cargo doc --workspace --no-deps --locked -j2`：通过。
- 根 workspace、tests/fixture、examples/plugins 的 fmt check：通过；既有 stable rustfmt 不支持的配置项警告未改动。
- examples/plugins wasm32 独立 workspace clippy（locked，warnings denied）：通过；全量测试亦覆盖真实示例构建及宿主互调。
- rust-analyzer：manifest、kernel、runtime、新增集成测试共 4 个文件，0 诊断。
- 主代理复核差异；实现代理独立只读复核未发现本单元阻断问题，不以测试通过代替整体作者接口完成。

## 遗留与下一单元

- 尚未实现共享 Rust 接口／客户端生成、模块级依赖别名宏、导出包装和不执行插件的构建产物清单生成。因此防止作者漏维护依赖的完整目标还没有达成，现有示例仍是显式清单的低层 SDK 消费者。
- input/output 自动描述及具体业务编解码方案尚未确认或实现；不得声称本单元能反射任意 Rust 类型、静态分析调用图或证明业务兼容。
- 后续沿 SDK 作者接口与既有打包入口继续接入；若需要旁路、特殊分支或扭曲职责才能实现，按用户约束先停下讨论，不硬接。
- 本单元可独立本地提交；不推送。整个任务仍进行中，不把此阶段报告当作最终完成报告。
