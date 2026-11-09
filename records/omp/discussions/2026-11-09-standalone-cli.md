# 独立 CLI crate 与首批命令讨论

本记录在 CLI 实现前建立。2026-11-09，用户确认补齐记录后继续实施。

状态：已完成；实现与验证见[完成报告](../reports/2026-11-09-standalone-cli-report.md)。

## 背景

原 `src/main.rs` 是宿主库包内的手写单组件 CLI。用户希望整理布局，独立 crate 生成 bin，保持库与命令行依赖隔离；命令行优先，便于 AI 验证。

## 讨论要点

- 选择 clap 4.x derive API，统一子命令、类型化参数、帮助和参数错误处理；不继续手写参数解析。
- clap 相比 argh 功能更完整，额外依赖只放在 CLI crate。查阅的 clap 4.6.7 要求 Rust 1.85，兼容项目 Rust 1.97，许可证为 MIT／Apache-2.0。
- 不先引入常驻服务、安装数据库或脱离进程的实例管理；当前 Kernel 状态在进程内。

## 已确认结论

- 增加 `kernel-cli` crate，生成名为 `kernel` 的二进制；核心 `kernel` 不依赖 clap，根包默认构建仍针对库。
- 迁走原二进制入口，不保留旧位置参数协议或第二套入口。
- `package <core.wasm> [--out-dir <directory>]`：复用 `PluginPackager`。用户明确要求默认直接输出当前目录，在插件工程根目录执行即生成根目录的 `plugin.toml`、`plugin.wasm`；不自动创建 `dist/greeter`。显式 out-dir 仅作覆盖。
- `inspect <package-directory> [--json]`：由库侧维护包读取规则，查看身份、能力、命令和依赖。仅查询声明，不承诺组件可运行或安全。
- `call --config ... --instance ... --capability ... --method ...`：配置启动，驱动一次调用，尝试清理本批实例，再退出；调用失败也要清理，清理失败不能返回成功。
- call 输入支持互斥的 `--data`、`--input-file`、`--stdin`；均未指定时使用空载荷，不默认等待 stdin。
- stdout 只放结果，stderr 放诊断；call 保留业务原始字节，不自动包 JSON。成功为 0、操作失败为 1、参数错误为 2。
- CLI 程序构造行为授权，运行配置不能自行授予权限。无 daemon、独立 start/stop、list-installed 或自动 Cargo 编译。
- 构建和验证使用 `scripts/cargo-safe`，不让子代理并行运行编译、测试或 formatter。

## 实现边界

- 根 workspace 增加 CLI 成员并明确默认成员；CLI 仅向下调用库 API。
- 参数声明、命令实现和薄 main 保持职责清楚，不为三个命令建立通用插件框架。
- inspect 所需的纯清单读取入口扩展现有包 IO 所有者，避免 CLI 再维护文件名和限长规则。
- 更新原二进制测试、相关文档和受影响构建调用；不改已有 examples 的库消费者定位。

## 待确认事项

无阻碍本次实施的关键事项。普通实现细节由助手按已确认边界决定。

## 下一步

实现独立 crate 和三个命令；用真实 guest 验证根目录打包、inspect JSON、配置互调、三种输入、退出码及清理失败。完成后写同名报告并本地提交，不推送。
