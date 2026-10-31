# smol 异步等待整理完成报告

日期：2026-10-31。讨论记录：[smol 子库与异步等待整理](../discussions/2026-10-31-smol-async.md)。

## 实现内容

- 使用 `async-lock 3.4.2`、`event-listener 5.4.2`、`futures-lite 2.6.1`，复用锁、通知和主动让出；不引入执行器或后台线程。
- root 忙槽/预约等待与停止排空改为“先监听、再检查状态”的通知式等待，删除这几处自唤醒重试。
- 执行槽 guard 先解锁再通知；空闲探测不通知；停止预约解除后广播。首次排队取消也广播，使取消不必等待占槽调用结束。
- 保留 FIFO、nested Busy/Reentrant、在途依赖调用、取消和宿主工作所有权语义。不修改公共 API、WIT、SDK、CLI 或正式示例代码。短时元数据锁仍用不跨 await 的标准库 Mutex。
- 主代理编写产品与文档；独立测试代理只新增内部调度测试，主代理审阅并独立复跑。

涉及文件：`Cargo.toml`、`Cargo.lock`、`src/kernel.rs`、`src/kernel/lifecycle.rs`、`src/operation.rs`、`src/kernel/tests.rs`、`README.md` 和本轮讨论/报告。

## 验证结果

以下命令均由主代理最终执行，退出状态全部为 0：

| 命令 | 结果 |
| --- | --- |
| `cargo test --workspace --locked -j2` | 5 单元测试、41 集成测试、1 SDK doctest 全部通过，无失败或忽略 |
| `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings` | 通过 |
| `cargo fmt --all --check` | 通过；环境 formatter 配置仍提示已有的 nightly 专用/弃用配置警告 |
| `cargo fmt --manifest-path examples/plugins/Cargo.toml --all --check` | 通过，同上 |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2` | 通过 |
| `cargo +1.97.1 check --workspace --all-targets --locked -j2 --target-dir target/msrv-check` | 项目 MSRV 全目标编译通过 |

新增内部测试直接推进真实 `run_queue`、`wait_idle` 和 `Reservation` 路径，检查停等期间不自唤醒、一次释放唤醒多个监听者、不持空闲兄弟槽等待、预约独立解除、取消不依赖槽释放，以及通知发生在监听前时由状态检查收尾。内部槽未装入 guest，不能据此宣称验证了 Wasm 执行；真实组件成功/故障、批次回滚、在途依赖调用、FIFO、Busy 和 drive 中断恢复仍由原有集成测试承担。

## 版本管理

- 已实际初始化 colocated jj，保留 Git 后端，沿用现有 Git 用户身份，无远端、未推送。
- `4a133d3f` / change `lqrxozrq`：此前已交付成果的初始基线；提交前重新验证 41 集成测试及 1 SDK doctest。
- 本轮异步改动单独整理于 change `umrqlnyv`，通过最终验证后填写完成描述并另开干净工作 change；commit ID 以最终 jj 日志及交付消息为准。
- 没有重写用户历史、丢弃文件或提交构建产物。

## 限制与后续

- 未做 CPU 基准，不能仅据测试声称具体性能提升；共用进度事件仍可能因其他实例释放而唤醒无关等待者。
- 未执行 Windows/macOS 运行验收或并发压力测试；无硬实时/硬抢占保证。
- `install` 仍同步编译；编译隔离、应用错误上下文、tracing 和图算法复用留给独立变更。
- 当前 DAG/no-callback profile 下动态 Reentrant 仍不可达，本轮没有把 Cycle 测试冒充动态重入验收。
