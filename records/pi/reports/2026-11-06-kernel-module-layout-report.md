# Kernel 模块归属调整完成报告

日期：2026-11-06

## 实现内容与涉及文件

- 将 builder、config、package、policy 提升为 `src/kernel/` 下的同级私有模块；limits 继续归属 config，现位于 `src/kernel/config/limits.rs`。
- `src/kernel/management.rs` 保留包登记、配置应用、装配/激活提交、批次停止及回执类型，移除原子模块声明和失去归属意义的重导出。
- 更新 `src/kernel.rs` 声明与类型导出、builder 内部导入、management 模块说明和 README 当前归属图。删除迁移后空目录，不保留旧私有路径转发层；历史记录保留。
- 对照父提交 `62ac41f5` 逐文件核对：package、limits 内容完全不变；其余 Rust 差异仅为模块声明、导入/重导出、可见性及模块说明。Kernel 核心、management 控制流和各公开方法实现未改动，`src/lib.rs` 公共门面原样保留。
- 未改依赖、SDK/WIT、配置格式、现有测试断言或后续性能优化 TODO。

## 内部可见性复核

| 项目 | 调整与实际消费者 |
| --- | --- |
| `Kernel::configure_profiled` | 从 management 私有调整为 `pub(super)`，供同级 builder 与 management 使用；保留原 profiler 上下文传递。 |
| `RuntimeConfig::{read_profiled, validate}` | 保留 `pub(super)`，移动后范围由 management 子树扩大到 kernel 子树；分别服务 builder，以及 config/builder/management。 |
| package 的文本上限、读取函数与 `PackageInfo` 三个字段 | 保留 `pub(super)`，有效范围由 management 子树扩大到 kernel 子树；读取供 config/management 使用，快照构造供 management 使用。兄弟模块访问所需的共同祖先为 kernel，不新增薄包装。 |
| policy 的六个内部方法 | 所有调用均在 Kernel 核心与 builder，将 `pub(crate)` 收窄为 `pub(super)`，仅 kernel 子树可见。 |
| `LimitOverrides::{validate, resolve}` | 保留 `pub(super)`，仍仅 config 子树可见。 |

无新增公开或 crate-wide 辅助接口。公开导出、运行时状态归属与授权语义不变。

## 验证结果

本次实际执行并通过：

- `cargo check --workspace --all-targets --locked -j2`
- `cargo fmt --all -- --check`
- `cargo test --workspace --locked -j2`：7 个单元测试、140 个集成测试和 1 个 SDK doctest 通过；原有 1 个手动性能实验保持 ignored。
- `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings`
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2`
- `git diff --check`；逐文件迁移内容比对；当前源码、README、examples、tests、SDK 和宏 crate 的旧私有路径引用检查。

回归包含默认拒绝/IO 前授权、限额校验顺序、prepare 不执行 guest、目录快照复用、部分登记保留、取消及批次启停，以及 profiler 的 Prepare/提交/激活关联。未新增或弱化行为测试。

本机验证日志：`/tmp/kernel-module-layout.8Xue3h/`（check、fmt、test、clippy、doc、review）；临时日志不是仓库交付物。现有 rustfmt 配置在 stable 下会报告被忽略的 nightly 选项及已弃用配置名，格式检查退出成功，本次未修改该配置。

## 遗留问题

无阻塞项。本次是私有模块结构调整，不包含性能优化或新的性能测量。完成复核后创建一个本地 jj 提交，不推送。

讨论记录：`records/pi/discussions/2026-11-06-kernel-module-layout.md`。
