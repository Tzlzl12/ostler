# 生命周期观测原型

日期：2026-11-05。

## 背景与讨论

用户优先希望在宿主内嵌展示核创建、插件启动、插件依赖分析耗时；先调研 VS Code、Envoy Wasm、Wasmtime，并由 Grok 与 Luna 独立评审。生命周期追踪与 CPU profiler 分开，不以几个汇总毫秒字段锁定数据模型。

## 已确认结论

- 默认关闭，可选的宿主持有采集句柄；构造前启用，失败和 Kernel 丢弃后仍可读取。Kernel 仍是唯一运行时所有者。
- 类型化阶段记录、稳定记录身份、操作分组及有限父子关系；复用已有制品/实例代际身份。失败尚无运行对象时记录仍成立。
- 明确配置读取/校验、Engine 创建、包读取、清单校验、编译、ABI 校验、装配、激活执行前复核、提交后等待、生命周期锁等待、实例化、init、批次发布与回滚；显式停止记录总耗时和结果。
- 时间为单调时钟历时，不是 CPU 或纯内核时间。异步历时含宿主暂停驱动、交错推进及依赖调用。父子阶段不可直接相加。
- 采集器自有有界活动记录及完成记录，独立丢弃/淘汰计数；属性也有界。业务载荷、配置全文、完整路径不采集。不在内核锁内调用用户回调，不改变生命周期语义。
- 第一版只提供快照；不做增量游标、通用 trace 框架、tracing subscriber、CPU 采样或普通调用追踪。以后可从同一记录适配外部工具。
- 库内部装配与启动保留真实关联；低层 assemble().into_specs() 再 activate 不猜测来源，不改变原有计划契约。
- Operation 丢弃不取消工作；显式排队取消与驱动丢弃/中断分开。
- 原型需要宿主消费示例、失败/容量/隔离/取消/丢弃测试及采集开销测量；所有实现由主代理复核、验证后本地提交，不推送。

## 可复用能力与取舍

复用 std::time::Instant、Arc/Mutex、VecDeque 及现有运行身份。tracing 擅长 span 与异步上下文，但宿主必须独立查询且不受 subscriber/filter 影响，因此不作为采集权威；不引入完整 OpenTelemetry SDK。新增自有模块只承担类型化生命周期记录及其有界快照，不实现通用日志/采样框架。

## 边界与下一步

观测归属现有 Kernel 模块下的独立 profiler 文件，不增加 crate 或 Manager；各阶段所有者原位埋点。API 名称、容量默认值为实现细节，需文档明确；若实现需要改变已确认核心方案则停止并重新确认。用户随后明确要求主代理直接处理，因此由主代理完成产品、测试、复核、报告与 jj 提交。

实现细化：parent 仅表达时间包含，submitted_by 表达可先结束的同步提交来源；不把 prepare/configure 的历时包装成包含异步执行的跨度。新增 InstanceStart 总历时，结束于 Ready，不含等待本批统一发布的时间。观测结构及阶段枚举允许后续扩展，首版不额外持有无界属性或依赖列表。

## 资料

- https://raw.githubusercontent.com/microsoft/vscode/main/src/vs/workbench/api/common/extHostExtensionActivator.ts
- https://raw.githubusercontent.com/microsoft/vscode/main/src/vs/workbench/services/extensions/common/extensions.ts
- https://www.envoyproxy.io/docs/envoy/latest/configuration/other_features/wasm
- https://docs.wasmtime.dev/examples-profiling.html
- https://docs.rs/tracing/latest/tracing/trait.Instrument.html
- https://opentelemetry.io/docs/concepts/signals/traces/
