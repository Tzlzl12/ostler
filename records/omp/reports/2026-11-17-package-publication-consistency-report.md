# 包发布一致性实现报告

日期：2026-11-17。
状态：代码与调用迁移已实现，Linux 针对性运行验证通过；macOS / Windows 未实测，不能视为跨平台验收完成。
方案：[统一方案与批准记录](../discussions/2026-11-17-package-publication-consistency.md)。
正式条目：[003](../../pi/todos/003-package-publication-consistency.md)。

## 实现

- `src/package/build.rs`：保持 PluginPackager::package 签名与两文件格式；拒绝已有目标；输入、元数据、编码和大小验证后在同父目录暂存，完整写入并关闭句柄后一次严格发布。成功只解除暂存清理责任；失败清理自己的暂存包。
- PackagingError 增加 TargetExists、PublicationUnsupported、Publication、Cleanup；普通 IO 保留 operation/path/source，提交失败保留目标与暂存路径；清理错误携带残留路径、清理原因和原始错误链，不取代主错误。StageGuard 仍记录结果，库不新增打印或订阅器。
- `src/package/publish.rs`：私有平台适配。Linux/macOS 复用 rustix 排他 rename；Windows 用 windows-sys 的 MoveFileExW(flags=0)，转换绝对/扩展 Unicode 与 UNC 路径并拒绝 NUL。不复制、不替换、不备份或降级。
- Unix 可确认的 NOSYS / NOTSUP / OPNOTSUPP 归为 Unsupported；含义不唯一的 EINVAL 保留原始 IO 原因，EXDEV 保留底层错误。错误归一化不是文件系统能力探测或远程事务保证。
- `Cargo.toml` / `Cargo.lock`：tempfile 3.27.0、rustix 1.1.6、windows-sys 0.61.2 按 packaging 与目标平台启用；离线解析锁文件，不升级无关依赖。
- `cli/src/args.rs` / `cli/tests/commands.rs`：--out-dir 必填，取消默认 `.`，保留 stdout 路径、参数错误 2 和操作错误 1；回归同时验证真实包能够调用 guest。
- `examples/prepare_plugins.rs`：显式输入 core 目录和新交付根目录；create_dir 原子占用根，create_new 写索引。失败可留下部分集合，下次换新根，不续写、不删除旧交付物。
- `tests/library_examples.rs`：改用隔离的新目标，覆盖元数据、编码、大小错误、输出 IO、已有完整包/文件/空目录/链接保护。
- README、examples/README.md、docs/src/not-this.md：同步接口边界、维护命令和平台限制，补充私有模块归属；普通示例仍读取固定 examples/packages。

实现前用 LSP 重新核对 package 和 PackagingError 引用。package 定义之外 7 个调用点分布于 CLI、维护示例、library_examples、client_generation。后者已有隔离的项目目录与全新包路径，不需语义改写；不为迁移数量机械修改正确调用。

## 实际验证

所有 Cargo 命令经 scripts/cargo-safe，限制 3 GiB 内存、256 MiB swap、单编译任务和单测试线程。

| 命令 | 观察结果 |
| --- | --- |
| `scripts/cargo-safe tree --offline --depth 1 --no-default-features` | 成功；根普通依赖未引入 tempfile、rustix 或 windows-sys 直接依赖 |
| `scripts/cargo-safe test --offline --locked --all-features --lib package::` | 22 通过：发布、竞争、错误、清理与既有 collection 回归；无忽略 |
| `scripts/cargo-safe test --offline --locked --features packaging --test library_examples packaging_` | 5 通过；元数据/编码/大小错误不发布，已有对象不变 |
| `scripts/cargo-safe test --offline --locked -p kernel-cli --test commands package_` | 4 通过；包含真实 SDK core 打包后启动并回显 Straße |
| `scripts/cargo-safe build --offline --locked --features packaging --example prepare_plugins` | 成功 |
| `scripts/cargo-safe check --offline --locked --no-default-features --lib` | 成功，默认库路径可独立编译 |

一次性 Python 场景实际启动构建后的 CLI 与维护工具，使用最小含元数据 core（不是运行时 ABI 夹具）：

- 维护工具生成两份完整新包及可解析索引；重复根和缺失参数被拒绝，原有输出不变。
- 缺第二份 core 时保留第一份完整包，无第二包或索引；重跑同一部分根被拒绝，不自动续写。
- CLI 相对新目录成功、inspect 成功；已存在目标、`.`、缺 --out-dir 分别按预期失败。
- 子进程 umask 027 得到目录 750 / 两文件 640，umask 077 得到目录 700 / 两文件 600；不修改父进程 umask。
- 无暂存包残留；脚本输入输出全部自动清除，未改固定示例交付物。

初次编译发现回归测试误写 rustix 常量 ACCES，已改为 ACCESS，随后上述针对性测试全部通过。rustfmt 已对本次 Rust 文件执行；全局 formatter 配置含 stable 不支持的 nightly 选项及旧 fn_args_layout 名称，产生配置警告，未修改全局配置。

## 审阅与保证边界

- 只增加 package 私有平台边界，不建设通用文件系统 trait、事务框架或第二套加载协议。
- 预检不承担并发正确性；提交后不执行必要写入或成功后清理，不误报已发布包。
- 整包不修改旧目标；集合生成仍非事务，不能冒充集合或运行实例原子切换。
- 不保证断电持久性、网络文件系统、恶意父路径变化或任意并发目录删除；进程在提交后返回前退出可能已发布完整包。

macOS / Windows 的分支与测试已实现，但当前环境只有 Linux target，没有对应运行环境，未进行编译或运行验收。Windows 两个 symlink 回归明确标记需要 Developer Mode/权限而忽略，须在具备权限的 Windows 环境显式运行；不是静默跳过后宣称通过。实际跨挂载点与不支持文件系统未做挂载级实验，现有测试验证错误映射及无降级代码路径，不把它写成真实跨盘验收。

## 交付范围

仅提交上述实现、调用迁移、必要说明及本任务讨论/报告/待办记录。用户既有 docs/README.md、docs/book.toml、docs/theme 及其他讨论记录保持原状，不混入提交。仅本地提交，不推送。

本地交付 change：`zopmzuvn`；Linux 运行验证通过，macOS / Windows 未实测。未推送。

交付记录校验：4 个记录文件的 18 个本地链接及引用标题有效。
