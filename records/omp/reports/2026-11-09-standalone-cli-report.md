# 独立 CLI crate 完成报告

对应讨论：`records/omp/discussions/2026-11-09-standalone-cli.md`。本报告与实现一起提交；最终提交 ID 见交付回复，未推送。

## 实现内容

- 新增 `cli/` 中的 `kernel-cli` crate，生成独立 `kernel` bin；根 workspace 默认成员仍是库，删除原 `src/main.rs` 与旧位置参数协议。
- `cli/src/main.rs` 为薄入口；`args.rs` 使用 clap derive；`commands.rs` 负责三个命令的宿主编排。clap 与展示所需的 serde_json 仅由 CLI crate 直接依赖。
- `package` 默认在当前目录直接生成 `plugin.toml`、`plugin.wasm`，仅显式 `--out-dir` 才改变目录。复用 `PluginPackager`，不自动调用 Cargo。
- `inspect` 支持文本与 JSON；库在现有包 IO 所有者中新增 `read_package_manifest`，共享固定名称、普通文件与 64 KiB 规则。此入口只查询声明，不读组件或证明可运行性。
- `call` 使用运行配置、程序侧授权和现有 Kernel 生命周期，支持互斥 data/file/stdin 输入；默认空输入，按实际配置限长，guest 执行前拒绝输入错误。调用失败仍清理，清理失败禁止成功输出；stdout 原样返回响应字节，stderr 转义诊断。
- 退出码为成功 0、操作失败 1、参数错误 2；保留 clap help/version，无交互确认和常驻服务。

## 涉及文件

`Cargo.toml`、`Cargo.lock`、`cli/Cargo.toml`、`cli/src/{main,args,commands}.rs`、`cli/tests/commands.rs`、`cli/tests/fixtures/mod.rs`、`src/kernel/package.rs`、`src/kernel.rs`、`src/lib.rs`、`README.md`、`examples/README.md`。原根 `tests/cli.rs` 的场景迁移到新 CLI crate，并扩展真实 guest 行为覆盖。

## 验证结果

所有 Cargo 命令通过 `scripts/cargo-safe` 串行执行，子代理未运行构建／测试／formatter。

- `build -p kernel-cli --locked --bin kernel`：通过。
- 初次实际调用检查发现 clap 自动参数组把 call 的必填参数也设为互斥；改为仅三个输入选项共享组。后续真实调用和输入冲突测试通过。
- `test -p kernel-cli --locked --test commands`：首轮 7 项通过，1 项因测试选用的大写 guest 在大载荷计算时耗尽 fuel 而失败。未调整宿主 fuel 或吞掉错误。
- 将该配置优先级测试改为真实 echo guest，隔离载荷准入与业务计算预算；单独重跑该项通过。8 项行为均有通过证据，未声称修改后重复整组运行。
- 覆盖根目录打包后直接调用、显式目录、JSON 声明、依赖互调、三种输入及互斥、配置限额、操作错误与诊断隔离、真实 guest stop-error 清理失败。
- `check --locked`：默认根包构建检查通过。
- `clippy -p kernel-cli --all-targets --locked -- -D warnings`：通过。
- 实际 `--help`、`--version`、`call --help` 和文本 inspect：通过；Cargo metadata 确认默认成员仅 kernel、根包无 bin、核心正常依赖图无 clap、CLI bin 名为 kernel。
- CLI 集成测试进程组峰值 1.2 GiB、swap 0。fmt 成功，但用户已有 rustfmt 配置中的 nightly-only／废弃选项发出警告，未修改全局配置。

## 遗留问题与边界

未运行全仓库测试。inspect 不是 ABI／安全检查；package 仍受已有覆盖与两文件非原子写入边界约束。CLI 授予的是本工具明确的配置／包加载／依赖启动行为，不是 OS 沙箱。无后台进程、跨进程实例管理或隐式 Cargo 构建。
