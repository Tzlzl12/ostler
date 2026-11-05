# 生命周期观测原型完成报告

日期：2026-11-05。按用户现场要求，由主代理直接实现与验证。

## 实现与归属

- `src/kernel/profiler.rs`：宿主持有的可克隆 Profiler、ProfileOptions、类型化阶段/结果/依赖标记、活动记录与完成环、有界快照；默认 64 / 256，零容量合法，标签最多 128 UTF-8 字节，丢弃/淘汰独立计数。数据结构及枚举允许后续扩展。不使用全局 subscriber、后台线程或用户回调。
- `src/kernel.rs`、`src/kernel/lifecycle.rs`：构造/Engine、安装/编译/ABI、激活排队与锁等待/重新校验、每实例启动总量及实例化/init、Ready/Publish、回滚/清理、停止总量。InstanceStart 到 Ready 为止，不含统一发布等待。
- `src/assembly.rs`：装配总量、候选、依赖展开、图校验，记录有界的选择标记。低层 plan.into_specs 后 activate 不推断来源。
- `src/kernel/management.rs`、`management/config.rs`、`management/config/builder.rs`：`.profiler(...)` 在准备前显式启用，配置读取/解析校验、包文件读取、已登记快照复用与内部连续操作关联。无配置时也可用 prepare 得到 Kernel 后调用低层接口；不改变 Builder 原有授权默认。
- `src/lib.rs`：仅导出必要宿主消费类型；未改 Cargo 依赖、SDK、WIT、业务协议或运行配置字段。
- `examples/profiler.rs`、`README.md`、`examples/README.md`：宿主自行渲染快照的真实示例及时间/保留语义。
- `tests/profiler.rs` 及 profiler 内部测试：新增 12 项集成、2 项单元，以及 1 项默认忽略、显式执行的开销实验。

## 聚焦 API 复核

| 项目 | 契约与结论 |
| --- | --- |
| P01 Profiler::new/default/clone | 采集生命周期独立于 Kernel；配置容量由可信宿主控制，clone 共享相同记录与时钟。未启用时不写入。 |
| P02 snapshot / ProfileRecord::elapsed | 锁内取得一致的有界拥有副本；时间单位 Duration，基于采集器单调起点，活动项用快照时间计算。完成顺序不是记录 ID 顺序，不作为游标。 |
| P03 KernelBuilder::profiler / prepare | 每次准备有独立 session，构造前错误仍可观察，失败后外部句柄有效；不额外授权任何文件或插件行为。 |
| P04 install/register/configure/assemble/activate/enable/stop | 原入口所有者和副作用保持；同步准备与异步执行分开，现有操作结果仍是错误详情权威。 |
| P05 关系与状态 | session → operation → 阶段；parent 只表示时间包含，submitted_by 表示可先结束的提交来源；运行 ID 在可用后附上。活动 → 明确结果或 Drop 中断；满额丢新记录、完成满淘汰最旧，不影响业务结果。 |
| P06 取消/丢弃 | Operation 丢弃不取消；驱动处理排队取消后标 Cancelled；Kernel 在结果产生前丢弃标 Interrupted，不冒充 guest stop。 |

状态入口已覆盖构造前失败、成功登记、同目录复用、计划消费、排队/推进/成功或回滚、停止和驱动丢弃。观测锁不回调 Kernel，埋点不在持有 state 元数据锁时获取观测锁。复核聚焦新增观测契约，不等于完整 Wasmtime/内核安全审计。

## 验证

以下最终检查退出 0，日志位于 `/tmp/kernel-profiler-*`（临时文件可能随后被清理）：

- `cargo test --workspace --locked -j2`：7 单元、140 集成、1 SDK doctest 通过；1 项开销实验默认忽略，已另行显式通过。
- `cargo fmt --all --check`。
- `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings`。
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2`。
- `cargo run --locked -j2 --example profiler -- examples/runtime.toml`：真实 greeter/uppercase 包启动与显式停止成功，active/dropped/evicted 均为 0。
- 同示例使用不存在的配置：预期退出 1，仍显示 ConfigurationRead/Prepare 的 Failed 记录，active 为 0。
- `git diff --check` 无空白错误。

首次全量回归在 CLI 测试发现已有构建变体的 ELF 在进入 main 前崩溃：直接运行无参数同样退出 139，GDB 报 corrupt string table index、栈在动态加载器中。仅刷新 `src/main.rs` 构建时间触发 Cargo 重建（无内容差异），相同 workspace CLI 测试及之后完整回归通过；未改 CLI 源码或断言，未因此改变 profiler 语义。

### 开销实验

命令：`cargo test --locked -j2 --test profiler measure_assembly_collection_overhead -- --ignored --nocapture`。

WSL2 Linux x86_64、Rust 1.99.1、debug 构建；预先安装真实组件，对单根无依赖装配交替执行开启/关闭采集，每组 9 × 2000 次。最终中位数：关闭 6154 ns/op，开启 9047 ns/op；复制已满 256 项快照平均 13737 ns/op。额外装配历时约 2.89 μs/op；该简单工作负载约增加 47%，不宣称零成本。日志中的 evicted=71754 为刻意重复装配使完成环淘汰的结果。

这是本机墙钟原型实验，不是生产基准、未埋点旧版本对照或性能承诺；未测多线程竞争、跨平台或 release 性能。

## 已知边界

- 全部数据是历时，不是 CPU 或纯内核时间；异步阶段含宿主未驱动间隔、其他工作及依赖调用。父子不可累加。
- 使用短互斥锁，不是无锁/硬实时；入队工作另持固定观测上下文，记录容量不替代业务入口节流。
- 不采集载荷、全文配置、完整路径及错误消息；失败细节从原返回值取得，不提供通用 Error 关联协议。
- 尚无普通调用追踪、CPU/fuel/内存统计、在线切换、增量游标、外部 trace 导出、专门 GUI。宿主消费接口与展示示例已提供，API 仍为原型。
- 构造/文件错误、复用、实际互调、图错误、激活复核、失败回滚、容量、代际/多 Kernel、排队取消及部分推进后丢弃均有测试。未强制注入 Engine 创建失败、并发快照压力或进程崩溃；不承诺 OOM 后还能记录。
- 测试按现有约定重建专项 target 缓存；没有额外清理用户构建产物，也未混入独立的磁盘清理文档提交。

讨论记录：[生命周期观测原型](../discussions/2026-11-05-lifecycle-profiler.md)。本任务只作本地提交，不推送。
