# 统一运行入口与输入边界重构

日期：2026-11-01
状态：已按确认契约完成实现、测试迁移和主代理独立验证；实际结果与限制见对应完成报告。

## 背景与确认

- 用户指出旧 PluginManager 包装 Kernel 后，业务调用仍需穿透回 Kernel；配置又把来源、候选与启用根绑在同一必选输入中。不能只按当前示例完成链路或按结构体数量判断设计。
- 本轮保留 Kernel 为唯一公共运行时所有者，删除 PluginManager，不另起替代包装。目录读取与输入适配继续分模块实现。
- 包来源不等于启用请求或授权；文件输入是可选适配，程序化操作不必构造 TOML 文档。
- 主代理编写产品、示例和文档；子代理独占全部新增/迁移测试。测试契约已先经只读审查。
- 起点为干净 jj change ylwmlvto，父提交 a4998e26。仅整理本轮改动，不改父层依赖升级，不推送。

## 职责与状态

| 概念 | 所有者与约束 |
| --- | --- |
| 编译制品及目录登记来源 | 同一 Kernel 制品记录；原始字节安装与目录登记仍有不同的身份规则，不维护独立可失效的目录 owner |
| 实例、能力绑定与在途工作 | 既有 Kernel；不新增生命周期状态机或执行器 |
| 目录包描述 | 返回的不可变快照，不是运行态权威或清理 owner |
| RuntimeConfig | 可选宿主输入文档；路径解析与声明式授权转换，不驱动、登记或执行 guest |
| AssemblyRequest | 已有的程序化启用候选/根/旧实例授权输入，不含包文件 IO |
| EnabledPlugins | 启用结果与停止顺序的回执，不持有 Kernel，Drop 不清理 |

## 冻结的操作契约

- `Kernel::register(directory)`：固定 plugin.toml/plugin.wasm、限长普通文件读取及同步 install，不实例化。目录登记按 id+精确version拒绝重复，不同版本可并存；成功的来源元数据随同一制品插入，不维护第二份制品表。
- `Kernel::install(manifest, bytes)`：原有字节入口行为不变。同清单身份可得到不同 ArtifactId，不自动成为目录登记，也不占用目录身份。
- `Kernel::packages()` / `package(&PackageId)`：仅查询目录登记，返回快照；列表按 PackageId 排序。无根、无实例时仍可查询登记。
- `Kernel::load_packages(paths)`：只收路径迭代器，返回 PackageLoadReport；逐项保留成功与失败，不检查启用字段、不原子回滚、不写盘。没有独立的批次准入错误，因此不再外包一层 Result。
- `RuntimeConfig::parse/read`：严格语法及输入形状检查，相对包路径仍相对于配置文件。允许缺少或空 roots，表示尚未提交启用意图；保留平面 TOML 的输入便利性，不为挪字段而制造新模型。
- `RuntimeConfig::assembly_request(&Kernel)`：无副作用转换；要求非空 roots，否则 ManagementError::Assembly(EmptyRoots)。查询当前已登记包和 Running 旧实例，严格授权/绑定，返回已有 AssemblyRequest；不读取 packages、不登记或驱动。
- `Kernel::enable(AssemblyRequest)`：assemble 后复用 activate/drive/wait，返回 EnabledPlugins。无 TOML、无路径亦可使用；失败回滚仍由既有内核处理。
- `Kernel::stop_batch(&EnabledPlugins)`：区分现有单实例 stop(id)，逆初始化顺序逐项尝试，只停新批，不停复用/外部实例，允许原回执重试。
- 所有便捷 future 仍只在宿主轮询时推进 Kernel；提交后丢等待不取消工作，原始 Operation 的取消与 poll/drive 入口保留。stop_batch future 丢弃时未提交的剩余停止不会自动发生。

## 修改与迁移边界

- 包登记/批次操作模块归入 kernel 现有所有者；IO 与配置保持内部子模块，不把流程全部塞进 kernel.rs。
- 移除 PluginManager、kernel()/kernel_mut()/into_kernel()、旧 plan/enable 接收 RuntimeConfig 的入口；不保留无真实兼容消费者的新旧双轨。
- 迁移 interaction、公开导出、README 当前设计图和用法；保留低层 minimal/CLI 及静态插件包格式。
- 不改 WIT/SDK、方法字符串契约、OS 权限、安装持久化、下载或热替换，不新增依赖。

## 验证重点

1. 无 roots/TOML，仅登记路径成功且零实例；主动启用空根仍拒绝。
2. 同 Kernel 裸 install 与目录身份隔离；目录重复在编译前失败，不消耗制品额度或覆盖原登记。
3. 程序化 AssemblyRequest 经统一 Kernel 完成真实互调，提供者日志/计数证明没有本地回显假覆盖。
4. 输入适配不隐式读盘或登记；配置相对路径、未知字段及严格授权保持。
5. 批量部分成功、失败回滚、逆序清理、旧提供者保留、外部消费者阻塞与重试的已有覆盖迁移而非删除。
6. 跨 Kernel 回执、旧 ID、历史淘汰、观察者/驱动丢弃和低层取消语义保持。
7. 主代理独立复跑全库测试、Clippy、fmt、rustdoc、MSRV 与独立 guest/示例；未覆盖项在完成报告中如实说明。

## 实际收敛与验收

- 删除公共包装而非重命名；来源元数据在原 State.artifacts 内维护，未增加第二个目录 owner。输入适配转换为已有 AssemblyRequest，运行方法不强制接收 RuntimeConfig。
- 原管理测试 18 条保留并迁移，新增 3 条验证登记/启用独立、原始安装与目录身份隔离、无 TOML 的真实跨组件调用。
- 主代理独立验证：5 单元、87 集成、1 SDK doctest，以及 Clippy、fmt、rustdoc、Rust 1.97.1 all-targets 检查全部通过。独立 guest 重建/编码后 interaction 输出 Hello, ADA!、minimal 输出 HELLO。
- 当前设计与用法已更新 README；这是已确认的公共 API 破坏性调整，未保留 PluginManager 兼容层，未增加依赖或修改父层历史。
- 取舍、联调异常及未覆盖项见 [完成报告](../reports/2026-11-01-kernel-boundaries-report.md)。完成后创建本地 jj 提交，不推送。
