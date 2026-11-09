# Cargo 验证资源保护完成报告（补记）

于 2026-11-09 经用户确认补写。对应提交：`ec72f729`（`fix: bound Cargo verification resources and nested build concurrency`）。

## 实现内容与文件

- `scripts/cargo-safe`：使用独立 systemd 用户服务，设置 3 GiB 内存、256 MiB swap 和整组 OOM 终止；执行前检查实际 cgroup 值。
- 入口保留调用环境和工作目录，默认设置 `CARGO_BUILD_JOBS=1`、`RUST_TEST_THREADS=1`，通过非阻塞文件锁阻止同仓库重复启动；退出及 INT／TERM 时清理对应服务。
- `tests/support/mod.rs`：集中建立嵌套 Cargo 命令，继承编译预算，未设置时默认一个任务。
- `tests/authoring.rs`、`tests/compiled_policy.rs`、`tests/library_examples.rs`：移除强制并发覆盖，复用该测试辅助入口。
- `README.md`：说明要求、使用方式和限制范围。未修改 WSL 或系统全局配置。

## 验证结果

- 临时进程限制为 64 MiB、禁用其 swap，再申请超额内存：实际 cgroup 上限和 OOM 分组生效，服务以 `oom-kill` 结束，峰值 64 MiB。
- 持有仓库锁后启动第二个受限入口：返回 75，未启动 Cargo。
- `bash -n scripts/cargo-safe` 及受限 `cargo --version`：通过；最终入口的 cgroup 前置检查通过。
- 受限测试编译检查通过；`library_examples` 10 项集成测试通过，进程组峰值 2.5 GiB、swap 0。

## 遗留问题

保护只覆盖通过该入口启动的进程树，不限制独立语言服务器、模型服务或绕过入口的命令。命令行显式并发参数仍可能覆盖默认值，不应主动扩大。未进行全量测试或再次复现 WSL 卡死。提交仅在本地，未推送。
