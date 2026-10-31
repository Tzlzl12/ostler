# smol 子库与异步等待整理

- 日期：2026-10-31
- 状态：实现与独立复核已完成；本轮完成报告见 `../reports/2026-10-31-smol-async-report.md`。
- 分工：主代理编写产品代码与管理 jj；子代理编写全部测试代码，不提交版本。

## 背景与已确认边界

用户允许采用 smol 的独立子库改进异步实现，要求实际启用 jj 管理版本。库仍由应用持有并驱动，不自行拥有主循环或强制使用 Tokio/smol 执行器；不修改 WIT、插件 SDK 同步 guest 语义、root FIFO、nested Busy/Reentrant 或已开始操作的取消契约。

已检查原 Git 仓库：没有提交、没有远端，38 个未跟踪文件对应此前已交付的内核、测试、记录及正式示例，无额外未知文件。已初始化 colocated jj，沿用已有 Git 用户身份；重新运行 workspace 测试，41 个集成测试和 1 个 SDK doctest 全部通过后，建立初始基线 `4a133d3f`（change `lqrxozrq`），另开干净工作 change。本轮不推送，不将自动工作快照当作完成提交。

## 复用选择与采用理由

- `async-lock`：smol 生态、执行器无关的异步锁，支持等待和非阻塞 try_lock，并提供 eventual fairness。用来替换现有 futures 锁，不自行实现锁队列。
- `event-listener`：提供执行器无关的通知等待。用“先监听、再检查谓词”的方式替换 root 等待预约/槽、停止排空时的主动自唤醒轮询。通知会丢失，不能先检查再注册监听，也不能把通知本身当作状态。
- `futures-lite`：复用 `future::yield_now` 表达每条 root 完成后的主动公平让出，删除自写 yield_once；这种有意让出与阻塞条件等待不同。
- 保留 `futures`：FuturesUnordered、oneshot 和 BoxFuture 已正确复用，没有理由为了统一品牌而改写。
- 暂不引入整个 smol 执行器、async-io、后台线程或 blocking 池：当前未开放异步 IO；安装编译的接口与资源归属需要单独设计，不能仅给同步 install 加 async 关键字。
- 错误处理、tracing、图算法不混入本次调度改动，后续按独立变更评估。

已核查 crates.io 官方元数据：`async-lock 3.4.2`（MSRV 1.85）、`event-listener 5.4.2`（1.60）、`futures-lite 2.6.1`（1.60），均为 Apache-2.0 OR MIT。Cargo.lock 固定实际解析版本；项目 Rust 1.97.1 全目标编译检查通过。

## 实现归属与不变量

修改集中于 Cargo.toml/Cargo.lock、src/kernel.rs、src/kernel/lifecycle.rs、src/operation.rs 和必要文档，不建立通用调度框架、不扩大公共 API。执行槽的宿主侧所有者负责在真实解锁后通知等待者；停止预约的释放同样必须通知。排空检查只是观察，不应由于探测空闲槽本身反复唤醒自己。

- 不持有一个执行槽等待另一个忙槽。
- listener 必须在检查预约/排空状态之前注册，醒来后重新检查真实状态。
- 预约只阻止新准入，原先运行链仍可继续访问保留依赖。
- guest 故障、批次回滚和正常停止都必须释放槽并唤醒相关等待者。
- 丢弃 drive future 不丢失已归内核所有的执行工作。
- 快照保持纯查询；取消仍只针对未开始操作，不引入隐含抢占。

## 验证计划

保留真实 Wasm 全量测试，并与独立测试代理确定通知等待的定向覆盖。内部单测如需构造持槽状态，必须明确只验证调度原语，不冒充真实组件验收；优先验证等待期不自唤醒、通知不丢失、预约释放、在途依赖调用、FIFO/取消、trap/rollback 后继续推进。执行全量 test、clippy -D warnings、fmt、rustdoc 和 MSRV check，再复核差异并创建独立本地 jj 提交。

## 实际收敛与验收

- `GuestSlot` 只包装现成异步锁与进度通知；`GuestGuard::drop` 先解锁再广播。`is_idle` 直接探测底层锁，不制造进度通知。
- `Shared.changed` 用于重新检查真实状态，不承载授权或生命周期状态。预约解除先释放元数据锁再广播。
- 排队取消也是进度来源：首次 QUEUED → CANCELLED 广播，重复取消不重复广播；已开始工作继续原有执行预算。
- 新增 `src/kernel/tests.rs` 的 5 个内部调度测试，由测试代理独立编写，使用计数 waker，不需要执行 guest。这些测试不替代原有真实组件门禁。
- 主代理复跑：5 单元测试、41 集成测试、1 SDK doctest 全通过；全 targets Clippy、根与独立示例 fmt、rustdoc -D warnings、Rust 1.97.1 全 targets check 全通过。
- 未做 CPU 性能基准或多平台运行；全局广播可能唤醒不相关等待者，当前限额下先保持简单。异步安装、IO 和动态 Reentrant 可达性不属于本轮新增验收。

下一步若继续，应单独评估同步组件编译的隔离与资源归属、应用层错误上下文，而不是把本轮完成误写成整个内核所有风险已关闭。

## 官方参考

- [async-lock Mutex](https://docs.rs/async-lock/3.4.2/async_lock/struct.Mutex.html)
- [event-listener Event](https://docs.rs/event-listener/5.4.2/event_listener/struct.Event.html)
- [futures-lite yield_now](https://docs.rs/futures-lite/2.6.1/futures_lite/future/fn.yield_now.html)
