# Kernel 模块归属与目录深度调整

日期：2026-11-06

## 背景

用户希望检查 kernel 包内同名私有模块的必要性，以及 `src/kernel/management/config/limits.rs` 的目录深度。已完成主代理、Grok 和 DeepSeek 的只读讨论，并根据实际调用关系形成调整方案。用户授权实施，且确认本记录及同主题完成报告的路径。

## 讨论要点

- `lib.rs` 是公共导出门面，私有 `kernel` 模块拥有状态、准入、排队与驱动；保留其名称和边界，不将其整体改名为 host。
- `management.rs` 实际协调包登记、配置应用、装配与激活提交、批次停止和回执，不是应删除的转发空壳。
- config、package、policy 有各自职责，不必全部作为 management 子模块；builder 协调 Kernel 构造，不是 RuntimeConfig 的构造器。
- limits 表达配置参数请求与宿主覆盖约束，应继续归属 config，不因缩短路径另起平行模块。
- 模块移动涉及真实可见性变化，不能仅凭 `pub(super)` 字样未变认定边界不变。

## 已确认结论

目标结构：

```text
src/kernel.rs
src/kernel/
  builder.rs
  config.rs
  config/limits.rs
  management.rs
  package.rs
  policy.rs
  lifecycle.rs
  profiler.rs
  tests.rs
```

- 将原 management 子树中的 builder、config、package、policy 迁移到 kernel 同级，保留 management 协调实现及回执类型。
- 保持 crate 根公共导出、公开签名、运行行为、SDK/WIT、依赖和运行配置格式不变。
- 内部可见性按真实调用最小开放；限于 kernel 子树或更小范围，不新增 crate-wide/public 辅助入口。
- 保留授权及校验顺序、目录快照复用、部分登记成功语义、准备阶段不执行 guest 和 profiler 的内部上下文关联。
- 更新当前 README 归属图与受影响模块说明；历史讨论和报告保留原文，不建立旧私有路径兼容层。
- 先检查与验证再创建本地 jj 提交，不推送。保留基线提交 `62ac41f5` 及未完成的后续优化 TODO，不实施启动性能优化。

## 待确认事项

无。若实施中发现必须改变公开行为或上述归属方案，应暂停相关工作并返回用户确认。

## 下一步

迁移模块声明、导出与内部引用；复核可见性和所有调用者；执行 locked workspace 测试、fmt、all-target clippy 和文档检查，复核差异后生成完成报告并提交。

完成报告：`records/pi/reports/2026-11-06-kernel-module-layout-report.md`。
