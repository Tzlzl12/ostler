# Astra Final 的 Wasm 运行域与生命周期

基线为 `1de67382`，使用 rustc 1.100.0、wasm32-unknown-unknown 和 Wasmtime 50.0.1。按 [实施索引](ostler-astra/ostler-astra-implementation-index.md) §4 记录已覆盖的联合场景。Astra 负责 Driver、生命周期、真实 Backend 及集成，Sol 负责运行限额和组合接纳。测试编写、验收与只读审查分别由独立上下文的 Astra 负责。

## 实际边界

- [Runtime](../crates/ostler/src/runtime/port.rs) 持有外部控制权。Instance、Group 和 Builder 持有非控制端。宿主可以轮询唯一 Driver，也可以用 Engine::run 组合业务与关闭结果。宿主提供同一单调时间域的 Clock。
- [激活规划](../crates/ostler/src/runtime/driver/plan.rs) 只排序新成员。每条固定边的 Provider ID 小于 Consumer ID，逆序收尾。Kahn 剩余集合可能包括受环阻塞的节点，诊断只返回沿真实 alias 闭合的路径。
- [执行](../crates/ostler/src/runtime/driver/execution.rs) 使用 Driver 持有的工作集合。根执行编号索引唯一余额，后代继承期限和余额。每个桥接请求的凭证跟随实际邮箱、等待项和子工作。真实故障撤销业务资格，未结子树继续占用原范围，结束后才交付根结果。
- [Backend](../crates/ostler/src/engine/backend.rs) 持有独立 Store 和共享 Component。正常调用返回可复用 Backend，技术故障时销毁。清理顺序让可执行资源先于编译额度释放。

## 测试与反例

| 证据 | 验收范围 |
| --- | --- |
| [driver.rs](../crates/ostler/tests/astra_runtime/driver.rs) | 联合 1、2、3、17 的跨域 Store 隔离、最后控制端释放、强制退出和关闭观察槽，含 CA-T10、RA-T04/05/35/42 |
| [execution.rs](../crates/ostler/tests/astra_runtime/execution.rs) | 联合 5、7、10 的真实嵌套调用、Guest 错误与 Trap、零等待队列、许可等待、Fuel 与期限竞争，含 XA-T17/23/46、LI-T12/19/21、EO-T06 |
| [lifecycle.rs](../crates/ostler/tests/astra_runtime/lifecycle.rs) | 联合 4、8、13 的方法授权、批内前向绑定、循环路径、回滚、停止闭合和当前身份恢复，含 XA-T05、IA-T26/49、EO-T59 |
| [run.rs](../crates/ostler/tests/astra_runtime/run.rs) | 联合 3、8、15 的一次最终轮询、清理失败合并和强制退出，含 RA-T45/46/47/51/53/54、EO-T58 |

测试侧在隔离副本中先确认 17 项正常通过，再分别注入三个可编译变异。跳过 import.allows 被只读别名越权断言检出。Permit 析构不归还对象数导致最后一次重新编译报 ObjectLimit。发布阶段保留 Ready 导致丢回复后的 Running 匹配数从 1 变为 0。三项分别对应 XA-T05、CA-T10、IA-T49。变异未写入交付源码。

独立审查发现并修正了引用键入域前漏检、活动期限未注册、超期 Init 成功事实丢失、实例化故障清理分类、批外直接依赖故障首因、异常父子关联及每轮失效项处理。复核进一步要求残余不出现在快照与活跃消费者闭合检查中，关闭提交立即记录激活失败，父故障前已发送的请求仍计费。[私有故障注入](../crates/ostler/src/runtime/driver/execution/tests.rs) 覆盖 XA-T28、31–35 和 XA-T38 的 Safe 矛盾分支。两项单元测试覆盖六个场景，包括根 Trap 时邮箱尚有请求、队列中子请求失效、已派发子工作和孙工作仍应继续。XA-T34 在入队点注入孙工作，验证第三个真实 Store 完成写入后才回复故障，未覆盖第三跳授权。XA-T38 的重复及错域完成尚未注入。

## 验证范围

本记录只覆盖 Wasm 执行路径。Native HostProvider、完整故障事件流、Assembly 物化及旧 Kernel 调用方迁移尚未完成。未以此处的测试代替其余领域验收。

## 验证命令

下列命令均使用仓库的 3 GiB 受限入口，单编译任务、单测试线程串行执行。

```sh
scripts/cargo-safe check --workspace --all-features --locked --message-format short
scripts/cargo-safe clippy --workspace --all-targets --all-features --locked --message-format short -- -D warnings
scripts/cargo-safe test --locked -p ostler --all-features --lib --test astra_engine --test astra_sdk --test astra_runtime
scripts/cargo-safe test --locked -p ostler --all-features --test astra_runtime
scripts/cargo-safe test --locked -p ostler --all-features --lib runtime::driver::execution::tests
scripts/cargo-safe test --locked -p ostler --all-features --lib
```

全工作区检查与 Clippy 已通过。统一命令权重后联合复验通过 49 项库测试、7 项 Engine、3 项 SDK 和 17 项 Runtime 测试。补充 XA-T34 后两项私有测试复验通过。独立静态复核确认残余不可见、激活首因、共享预算和失效队列处理四组问题已修正。Clippy 在加入私有测试后检出重复加载 SDK 构建夹具，测试侧统一 lib 单测入口后全目标 Clippy 和 49 项库测试复验通过。全工作区测试尚未运行。
