# Astra Final 错误与观测

基线 `758e3917`。依据 [实施索引](ostler-astra/ostler-astra-implementation-index.md) 和 [领域规范](ostler-astra/ostler-astra-10-error-observation.md)。沿用 rustc 1.100.0、Wasmtime 50.0.1 和现有 Cargo.lock。主控 Astra 负责 Driver、生命周期、资源准入和公共 API 集成，events 与 eo_errors 负责通道和错误格式化。eo_tests、observation_accept 独立负责测试与验收。eo_review、eo_recheck 和 observation_final 做只读审查。

## 公共契约

- [观测通道](../crates/ostler/src/runtime/observation.rs) 默认关闭。将 observation_channel 返回的唯一生产端放入 RuntimeConfig.observation，宿主独立消费 recv。队列满时丢弃最新事件，序号仍计入尝试。排空后检查 stats 的 end、dropped_full 和 saturated，最后一条事件也可能丢失。自定义 Waker 在锁外唤醒。若唤醒 panic 后两次处置 panic 对象也连续 panic，遗忘最后的对象以终止递归。
- [快照](../crates/ostler/src/runtime/driver/observe.rs) 按真实实例 ID 投影，残余占用仍计入实例额度。接纳计数含已预留份额和查询自身。水位用于对齐当前事实，无法推断历史结果。Detailed 耗时包含等待，父子耗时有重叠。
- [错误模型](../crates/ostler/src/runtime/outcome.rs) 调整了拒绝和清理失败变体。调用方需解构 LimitViolation、FaultSummary 和 StartCause::AfterExecution。技术故障保留执行标识、阶段和进入证据。业务字节仍可由调用者读取，报告格式化省略原始载荷与 panic 文本。

## 审查及反例

首次审查发现 Stop 故障投影丢失进入证据，内部请求漏记，执行耗时与事件取样不同步，自定义唤醒连续 panic 可能提前遗忘对象，关闭报告可能误计此前的实例化故障。修正后独立复核未发现这五项仍有阻断。复核还发现 Init 同时超时和输出超限会丢失成员及超限信息。[激活结算](../crates/ostler/src/runtime/driver/lifecycle.rs) 现保留成员、阶段和完成事实，可细化已记录的同次超期，其他既定首因保持优先。

## 验收映射

| 用例 | 场景 |
| --- | --- |
| [交付](../crates/ostler/tests/astra_observation/delivery.rs) | EO-T05、32–39、42、45–47、49–51、55–56 的可选通道、慢消费者、强退、致命失败、脱敏及取消后故障 |
| [真实组件](../crates/ostler/tests/astra_observation/guest.rs) | EO-T04、40、43–45、49–54、56–57 的真实嵌套调用、失效绑定、Ready 视图、父子计时、满队列和资源释放 |
| [通道边界](../crates/ostler/src/runtime/observation/tests.rs) 与 [执行结算](../crates/ostler/src/runtime/driver/execution/tests.rs) | EO-T41、48、51 的残余子树、序号耗尽和 UTF-8 截断 |
| [Runtime](../crates/ostler/tests/astra_runtime/) 和 [Native](../crates/ostler/tests/astra_native/) | EO-T06–08、13–20、22、24–31、58–59 涉及的回调、真实调用、回滚、关闭、最终轮询和当前身份恢复 |

批量启动期间 Existing Provider 故障，旧的 ProviderUnavailable 无法定位受影响成员。现按固定绑定记录首个受影响成员与 Provider 的真实 ID，可由成员报告关联 batch_key，无需新增索引。

Wasmtime 50.0.1 的 component/func/typed.rs 第 2758、2781 行对非法 result 判别值返回普通错误。EO-T10 要求无法细分时避免猜测，故此路径保留 EngineFailure，仍按 EO-T57 校验真实故障事件、报告与资源处置。能下转为 Trap::InvalidDiscriminant 的错误走 AbiFault，不做字符串匹配。

[新 Guest](../crates/ostler/tests/astra_observation/late_init.rs) 由测试宿主以 wasm32-unknown-unknown、release、locked 编译并实际组件化。EO-T07 在 8 字节限额下等待外部放行，Init 晚到并返回 32 字节，验证超期、输出大小及独立 Stop。LA-T24 在 Init 中触发 Existing 故障，校验真实绑定双方和回滚。独立复核确认普通回滚和关闭接管均可关联成员键。

本轮未改变 WIT。所有权为 Driver 独占生产端，Receiver 只共享传输状态。事件不携带 Backend、Component 或 Runtime 控制端。默认开启通道时使用 Basic、256 个槽、每项 2048 逻辑字节，固定字段按 128 字节计。默认值沿用规范，未做吞吐或驻留内存基准。旧 Kernel 和 CLI 消费方的整体替换及 Assembly 留待后续。

## 验证结果

- `scripts/cargo-safe check --workspace --all-features --locked --message-format short` 通过。
- `scripts/cargo-safe test --locked -p ostler --all-features --lib --test astra_engine --test astra_sdk --test astra_runtime --test astra_native --test astra_observation` 由独立测试侧实测，库内 51、Engine 7、SDK 3、Runtime 17、Native 17、Observation 13，共 108 项通过，0 失败、0 忽略。受限服务用时约 111 秒，内存峰值 1.6 GiB。
- 本轮覆盖联合场景 11 和关联回归，未跑全工作区测试。EO-T03、09、11、12 等未取得本轮直接验收证据，不能据此判定全部领域条款通过。
- `scripts/cargo-safe clippy --workspace --all-targets --all-features --locked --message-format short -- -D warnings` 在加入两个回归后复跑通过。变更的 Rust 文件通过 `rustfmt --edition 2024 --config skip_children=true --check`，稳定版忽略仓库的 nightly 格式选项。
- EO-T49 反向验证在隔离副本将 watermark 的 attempted 替换为 enqueued。运行 `scripts/cargo-safe test --locked -p ostler --all-features --test astra_observation delivery::watermark_counts_lost_events_and_shutdown_keeps_no_history -- --exact`。编译成功，断言实际 Some(1)、预期 Some(1200)，退出 101，检出该错误。变异未写入交付源码。
