# 仓库 `crates/*` 虚拟工作区重组与 CLI 分步演进方案

日期：2026-11-26

参与者：总指挥、Codex（Astra）

背景：核心库四项可用性重构已收口于 `main`（`1431e28`）。鉴于后续还将在工作区内陆续扩展 CLI 及更多周边功能包，决定**先将仓库重构为标准的 `crates/*` 虚拟工作区（Virtual Workspace），再分步推进 CLI 及后续模块建设**。

工作区迁移由 `17282dc` 收口。`tools` 和 `run` 分别由 `9759cb1` 和 `7b80cb7` 交付。用法见[命令行章节](../docs/src/cli.md)，验收见 [tools 测试](../crates/cli/tests/tools.rs)和 [run 测试](../crates/cli/tests/run.rs)。本稿归档于原路径。

---

## 一、现状诊断：为什么要先重组目录再加新功能？

迁移前的仓库采用“根包（`ostler`）+ 顶层散落子包”的混合结构。基线为 `1431e28`。
- 仓库根目录直接承载 `ostler` 自身的 `src/`、`tests/`、`examples/`，同时平铺了 `cli/`、`sdk/`（内嵌 `sdk/macros/`）、`policy-macros/`，并与 `docs/`、`discuss/`、`records/`、`scripts/`、`wit/` 混排。
- **扩展阻力**：后续新增功能 crate 时，继续往根目录平铺会导致顶层目录迅速失控；若只把新包放进 `crates/`，又会形成“主库在根、旧子包在根、新包在 `crates/`”的三轨割裂。
- **依赖版本分裂**：5 个 `Cargo.toml` 各自手写依赖版本，未收口至 `[workspace.dependencies]`（当前构建 `kernel-cli` 时已出现 `wit-parser 0.261.0` 与 `0.263.0` 双版本重复编译）。
- [协作约定](../AGENTS.md) 随迁移更新模块路径和阶段范围，继续由裁判负责验收测试，实施侧负责实现。

---

## 二、第一步实施：`crates/*` 虚拟工作区迁移

保留五个 Cargo 包名（`ostler`、`kernel-cli`、`kernel-sdk`、`kernel-sdk-macros`、`kernel-policy-macros`）和 `kernel` 二进制名。虚拟工作区的默认成员为 `crates/ostler`，`--workspace` 覆盖五个成员。示例及集成测试随各自的包迁移，独立 Guest 工作区继续使用自己的锁文件。业务 API、CLI 参数、运行时行为、WIT 内容和验收断言沿用原契约。

```text
Cargo.toml
Cargo.lock
crates/
  ostler/          # 核心库、宿主示例、预构建插件包、集成测试
  cli/             # kernel-cli 源码及集成测试
  sdk/             # Guest 作者接口
  sdk-macros/      # 原 sdk/macros
  policy-macros/   # 宿主行为策略宏
wit/plugin.wit
docs/
discuss/
records/
scripts/
```

### 1. 依赖与资源归属

- [根清单](../Cargo.toml) 统一包版本、edition、MSRV，以及路径依赖和可共享版本的第三方依赖。成员保留各自的功能开关。核心库对 `syn` 只启用 parsing/printing，两个过程宏包使用默认功能或额外的 full，`tracing-subscriber` 也有两种默认功能设置，这两项继续由成员单独声明。
- [根锁文件](../Cargo.lock) 中 Wasmtime 50.0.1 及其内部绑定依赖 `0.261.0` 的 Wasm 工具链。直接依赖的 `wit-component` 已全部固定在 `=0.263.0`，SDK 的 `wit-bindgen` 另有自己的传递依赖。依赖收口保留解析结果。
- [宿主绑定](../crates/ostler/src/component.rs#L18)和 [SDK 绑定](../crates/sdk/src/lib.rs#L10)均读取顶层 `wit/plugin.wit`。[示例 Guest 工作区](../crates/ostler/examples/plugins/Cargo.toml#L6)依赖同级 `crates/sdk`。示例源码默认通过包内 `CARGO_MANIFEST_DIR/examples` 读取交付物，仓库根下执行的显式命令改用 `crates/ostler/examples/…`。
- `scripts/cargo-safe` 继续从仓库根使用 `target/cargo-safe.lock`。README、AGENTS 和 mdBook 中受影响的活动路径随迁移更新。

### 2. 裁判测试路径交接

下表记录两组验收测试在迁移中的路径适配。适配保留既有断言，从外层工作区派生的编译目录继续使用独立子目录，避免与外层 Cargo 争抢 target 锁。

| 新位置 | 路径适配 |
| --- | --- |
| [核心 Guest 夹具清单](../crates/ostler/tests/fixture/Cargo.toml#L21) | SDK 路径改为 `../../../sdk`。`tests/support/mod.rs` 的包内夹具目录本身仍有效。 |
| [作者集成测试](../crates/ostler/tests/authoring.rs#L166)、[Guest 客户端生成](../crates/ostler/tests/client_generation.rs#L106) | SDK 指向 `CARGO_MANIFEST_DIR` 的同级 `sdk`。作者测试的 `examples/plugins/contracts` 仍从核心包定位。 |
| [作者测试](../crates/ostler/tests/authoring.rs#L166)、[客户端生成](../crates/ostler/tests/client_generation.rs#L106)、[宿主客户端](../crates/ostler/tests/host_client.rs#L158)、[示例消费者](../crates/ostler/tests/library_examples.rs#L68)、[编译期策略](../crates/ostler/tests/compiled_policy.rs#L81) | 外层编译目录回溯到仓库根 `target/`。已有 `CARGO_TARGET_DIR` 覆盖的入口须保留覆盖行为。宿主客户端生成的 `ostler` 依赖仍用核心包目录。编译期策略中供宏与运行时共同使用的 `target/policy-fixture-packages` 字面路径以核心包为基准，可和嵌套编译缓存分别处理。 |
| [CLI 日志](../crates/cli/tests/logging.rs#L8) | 工作目录改到同级 `ostler` 包即可沿用 `examples/runtime.toml` 和 `examples/packages` 参数。 |
| [CLI 夹具](../crates/cli/tests/fixtures/mod.rs#L48) | 仓库根用于共享编译缓存，核心包根用于示例交付包和 `tests/fixture/Cargo.toml`。 |
| [CLI 命令](../crates/cli/tests/commands.rs#L53) | 同级 `crates/sdk` 路径已经有效，嵌套编译缓存需从 `crates/target/authoring-build` 改回仓库根的 `target/authoring-build`。 |
| [策略更名夹具](../crates/ostler/tests/policy-fixtures/renamed/Cargo.toml#L10)、[策略再导出库](../crates/ostler/tests/policy-fixtures/reexport-lib/Cargo.toml#L10) | `../../..` 仍指核心包根，保持原样并用各自的锁文件验证。 |

### 3. 验证与提交

最小验证为仓库根执行 `cargo-safe run --locked -p ostler --example minimal` 加载预构建插件、`kernel-cli call --config crates/ostler/examples/runtime.toml` 调用示例，以及基于独立 Guest 清单的 locked Wasm 检查。总指挥适配上述测试路径后执行工作区全量 `check`、`test`、严格 Clippy。结构迁移、活动路径及测试适配应在一个可独立验证的提交中收口，CLI 功能另行按第三节推进。

迁移提交 `17282dc` 通过工作区 locked check、全目标严格 Clippy、全量测试、独立 Guest 工作区的 locked Wasm check 和 mdBook 构建。全量测试 271 项通过、0 项失败、1 项忽略。Cargo metadata 确认五个成员和唯一默认成员 `ostler`。预构建插件示例输出 `HELLO`，CLI 配置调用输出 `Hello, ADA!`。

---

## 三、早期 CLI 提案与归档结论

以下保留迁移时的 CLI 提案。实际首期交付 `tools` 和 `run`。

1. **Step 2A — 交付与免配置直调闭环**：
   - `generate-client --host`：对接 `ostler::generate_host_client` 生成宿主侧 `HostClient`；
   - `build-index <root> <pkg-dir>... --output <plugins.toml>`：对接 `ostler::build_collection_index` 显式构建集合索引（不扫盘、`create_new`）；
   - `call --package <dir>`：与 `--config` 互斥，对接 `PackageRef::read` 支持单包免配置冒烟调用。
2. **Step 2B — 静态核验与装配诊断**：
   - `verify <pkg-dir | plugins.toml>`：使用 `ArtifactCompiler` + 清单/摘要核对，对单包或整个集合做真正的离线编译与 ABI 门禁校验（弥补 `inspect` 不检查 `.wasm` 的空白，且不执行 guest `init`）；
   - `plan --config <runtime.toml> [--json]`：仅执行 `RuntimeConfig` → `Kernel::assemble`，输出绑定目标、原因、初始化拓扑顺序或歧义详情，不启动实例；
   - `call --profile`：调用并停止后向 `stderr` 输出结构化阶段耗时表，保持 `stdout` 原始响应字节纯净。
3. **Step 2C — 插件构建辅助（按需评估）**：
   - 评估将 [`examples/build_plugin.rs`](../crates/ostler/examples/build_plugin.rs) 提炼为 `build` 子命令（驱动 `cargo build --target wasm32-unknown-unknown` + `PluginPackager`），让插件作者无需手敲底层编译命令。

`generate-client --host` 可独立复用[库侧宿主客户端生成器](../crates/ostler/src/client_generation.rs)。`build-index` 草案需要先确定输出位置契约。[索引构建](../crates/ostler/src/package/collection.rs#L281) 按指定根目录计算相对包路径，[读取](../crates/ostler/src/package/collection.rs#L200) 却按索引文件所在目录解释这些路径。两者所在目录不同时，草案仍可生成文件，但消费者会去错误的位置找包。迁移前的原型保留在 Git stash。`run` 已覆盖用工具配置调用单个目录包及其依赖的场景。
