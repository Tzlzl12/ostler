# Astra Final 装配规划与物化

基线 `d2906735`，rustc 1.100.0，Wasmtime 50.0.1。依据 [实施索引](ostler-astra/ostler-astra-implementation-index.md) 联合场景 12 和 [Assembly](ostler-astra/ostler-astra-11-assembly.md)。主控 Astra 负责匹配、物化、公共 API 和 DAG 复用，assembly_budget 负责输入与预算。assembly_tests 和 materialize_tests 分别独立负责静态与真实运行测试，assembly_review 和 assembly_final 独立审查与复核。

## 接口与所有权

启用 ostler 的 `assembly` 特性，从 [ostler::assembly](../crates/ostler/src/assembly_astra/mod.rs) 使用以下入口。未新增依赖，WIT 保持不变。

- 只有 ComponentInfo 时，用 resolve 取得 AssemblyPlan。计划仅持有静态描述、摘要、来源长度、成员键、可选标签、固定边和可选域 ID。宿主逐个读取并检查来源，选中后重新读取并核实完整内容，编译后调用 materialize。即使没有实际使用已有实例，传入过 Existing 就必须给出同域 target。
- 已有 Component 时，用 resolve_compiled。所有候选必须同属一个真实 Engine。按批次键取回原对象，两个独立编译的相同文件保留各自许可。只有进入实际批次的对象会被输出持有。
- 宿主用 ActivationBatch::members 和 InstanceSpec::bindings 逐边复核，然后调用 Runtime::start_batch。Driver 复查真实 Engine、身份、状态和方法授权。规划期间不发送命令、不占用实例额度。
- [共享图](../crates/ostler/src/runtime/graph.rs) 只遍历新增成员。删除 Driver 私有的重复排序逻辑。既有 Kernel 和 CLI 仍使用旧导出，在调用方迁移前保留原实现。AS-T53 在新规划器内没有登记或名称索引，全仓旧接口清理尚未完成。

## 选择与预算

[规划器](../crates/ostler/src/assembly_astra/resolve.rs) 对所有输入做结构检查，按根输入顺序深度展开。未选中的依赖语义不参与选择。Auto 只访问完整 CapabilityId 所在桶，调用契约侧的方法子集判断，排除自己。按真实身份计数，歧义不会因诊断截断变成唯一匹配。输出按批次键排序。

[预算](../crates/ostler/src/assembly_astra/budget.rs) 复用 Runtime 的 64 字节结构权重和描述符计量。限制全输入导入数，另计物化输出字节和工作量。工作单位覆盖候选、接口、方法、索引、检查、图和诊断。对有序表查找按 1 加 5 倍元素数二进制位长预扣，批次追加按已有成员数预扣。工作量用于准入，不等同于运行时间。

独立审查发现 [物化](../crates/ostler/src/assembly_astra/materialize.rs) 的缺件诊断可复制过长键，输入导入数被输出重复扣减，深比较与绑定查找漏计。现先检查诊断额度，单独计量输出和比较，按实际表大小预扣绑定查找。复核确认三项修正及有序别名合并语义。另将多根处理顺序调整为输入顺序。

## 证据映射

| 验收 | 测试或审计 |
| --- | --- |
| AS-T01–05、11–28 | [静态选择](../crates/ostler/tests/astra_assembly/static_cases.rs) 的根、身份、默认指令、完整版本、方法、自绑定、歧义与环 |
| AS-T06–09、29、41–44 | [Existing](../crates/ostler/tests/astra_materialize/existing.rs) 的真实域、忙碌 Native、失效边、快照及最终接纳 |
| AS-T10、37 | [白盒矛盾输入](../crates/ostler/tests/astra_assembly/contradiction.rs) 分别改变来源大小及描述符，保持摘要不变 |
| AS-T30–36、38–40、45、49–51、54 | [真实物化](../crates/ostler/tests/astra_materialize.rs) 的 SDK Guest 编译、组件化、对象身份、来源重读、材料、逐边批准及独立 Store |
| AS-T46–48 | [预算](../crates/ostler/tests/astra_assembly/budgets.rs) 的稀疏索引、稠密扫描和诊断截断 |
| AS-T52–53 | 静态入口无需 Runtime，结合计划字段、依赖和旧导出审计。旧实现仍在迁移范围内 |

## 工作量实测与反向验证

`scripts/cargo-safe test -p ostler --all-features --locked --test astra_assembly -- --nocapture` 通过 14 项。`scripts/cargo-safe test -p ostler --all-features --locked --lib engine::contradiction -- --nocapture` 通过 1 项。以下是受限测试构建的一次观测，不能外推为生产延迟保证。

- AS-T46 首轮稀疏用例超出默认预算。移除选中目标重复查表，有序合并指令和导入后，64 根 × 64 别名 × 256 候选得到 4032 条绑定。通过对公开工作限额二分求得 774935 单位，实测约 14.8 ms。
- AS-T47 同能力桶中 192 个候选仅缺最后一个方法，每个导入申请 15 个方法。默认 100 万单位约 64.2 ms 后明确拒绝。仅在测试中放宽工作上限，完整选择约 994 ms。保留默认值。
- 隔离源码副本的 AS-T21 跳过方法子集检查，MissingProvider 断言检出。AS-T31 将独立编译对象按摘要替换为首项，实例键对应的真实对象断言检出。AS-T42 遗漏 target 校验，WrongRuntime 断言检出。均实际运行到断言失败。共享构建缓存曾复用变异产物，执行 `scripts/cargo-safe clean -p ostler --profile test` 后从原源码重编并复验，未提交变异。

## 联合复验

- `scripts/cargo-safe test --locked -p ostler --all-features --lib --test astra_engine --test astra_sdk --test astra_runtime --test astra_native --test astra_observation --test astra_assembly --test astra_materialize` 独立复验通过 133 项，0 忽略。库内 52、Engine 7、SDK 3、Runtime 17、Native 17、Observation 13、Assembly 14、物化 10。含真实 wasm32-unknown-unknown Guest 和新增预算回归。服务约 135 秒，峰值 2 GiB。未运行旧接口和其他 crate 的全工作区测试。
- `scripts/cargo-safe check --workspace --all-features --locked --message-format short` 通过。另以 `scripts/cargo-safe check -p ostler --no-default-features --locked --message-format short` 及追加 `--features assembly` 分别验证最小构建，两者通过。
- `scripts/cargo-safe clippy --workspace --all-targets --all-features --locked --message-format short -- -D warnings` 通过。新模块、Runtime、Engine、库入口及新增测试使用 `rustfmt --edition 2024 --config skip_children=true --check` 通过，稳定版忽略 nightly 配置。旧 Kernel 文件只调整导入，保留原有格式。
