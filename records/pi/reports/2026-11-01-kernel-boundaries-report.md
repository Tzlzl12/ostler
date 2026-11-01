# 统一运行入口与输入边界完成报告

日期：2026-11-01
状态：已完成本轮实现、迁移和主代理独立验证；本地提交由主代理整理，不推送。

## 本轮改变的设计假设

旧实现把“目录包/配置与内核执行职责不同”直接映射为一个持有 Kernel 的公共 PluginManager，但调用者仍要穿透它使用 Kernel，目录身份索引又引用另一对象的制品。本轮不按结构体数量判断，而是重新确定权威状态与输入用途：

- **一个运行所有者**：Kernel 继续拥有编译制品、实例、绑定和在途工作。目录来源作为 `Artifact.directory: Option<PathBuf>` 随制品一次插入，只有目录登记为 Some；不再维护另一份可失效目录表。
- **操作独立**：包登记只需要路径；装配/启用只需要已有 AssemblyRequest，不读取包文件或 TOML，也不要求先使用配置解析器。
- **文档不是运行模型**：RuntimeConfig 保留为可选平面 TOML 适配；包来源可以独立使用，roots 可缺少/为空；表达启用意图的转换阶段才拒绝空 roots。
- **保留有意义的值类型和模块**：PackageInfo 是登记快照，AssemblyRequest 是输入，EnabledPlugins 是结果回执，不是运行包装；IO、输入适配、批次操作仍分模块，未把所有实现塞进 kernel.rs。

## 变更与迁移

- 删除 PluginManager 及 kernel/kernel_mut/into_kernel、旧 plan 和以 RuntimeConfig 为参数的运行入口；没有替代包装或兼容双轨。
- 原管理模块迁入现有所有者下：`src/kernel/management.rs`、`src/kernel/management/config.rs`、`src/kernel/management/package.rs`。包读取文件本身未改内容。
- `src/kernel.rs` 添加制品来源元数据及统一插入路径；裸字节 install 仍允许同身份多制品，不占目录身份。没有把目录去重策略偷偷加到旧入口。
- `src/lib.rs` 调整导出；同一 Kernel 提供 register、包查询、批量加载、enable、stop_batch，以及原有 install/assemble/activate/submit/stop/poll/drive。
- `examples/interaction.rs` 直接使用同一 Kernel，CLI 参数和输出不变；`examples/runtime.toml` 只更新角色注释，不为形式改布局。README 更新当前所有者/输入关系、调用链及无需 TOML 的用法。
- `tests/management.rs` 的原 18 条覆盖全部迁移，再新增 3 条边界用例；其他测试与 SDK/WIT/CLI 产品代码未改，没有新增依赖或改动锁文件。

产品、示例、记录由主代理编写，全部测试代码由子代理编写；主代理只读复核测试并独立执行最终命令。

## 聚焦接口复核

下列针对本轮所有改变的公共入口、移除的入口及核心插入协议复核，不是全项目/安全审计。保留的错误、回执和描述值类型未重新设计，其余基础内核契约沿用既有行为测试。

| 编号 / 入口 | 输入、结果与边界 | 结论 |
| --- | --- | --- |
| B01 Kernel::install / install_with_directory（私有） | 裸字节入口传 None，目录入口传 Some；共用现有声明/额度/ABI检查，成功后在一条制品记录内同时插入组件和来源，失败不插入 | 保留旧语义并统一状态维护 |
| B02 Kernel::register | 同步限长 IO/编译；只按已有目录登记拒绝重复，且早于组件读取/编译；同清单裸制品不冒充包登记；返回快照 | 复核及真实目录/额度测试通过 |
| B03 Kernel::packages / package | 分别返回按 PackageId 排序的目录快照、精确身份的可选快照；过滤 directory=None，不推断裸安装为登记；不表示实例 Running | 复核通过；直接读取唯一制品状态 |
| B04 Kernel::load_packages | 只接收路径迭代器，直接返回逐项报告；空迭代器为无操作，坏路径记单项失败，成功项保留；无根/配置/启用前提 | 原混合前提已移除 |
| B05 RuntimeConfig::parse / read | 文本形状/未知字段/限长规则保留，roots 可缺少/空；read 仍按配置文件父目录解析包路径，不登记或执行 | 修改有回归证据 |
| B06 RuntimeConfig::assembly_request | 查询目录登记和实例快照，转换名称/包身份/授权；空根返回 Assembly(EmptyRoots)，非法目标仍失败；不读取 packages、不预约、不执行；完整图校验交 assemble | 输入适配而非运行 owner |
| B07 Kernel::enable | 消费 AssemblyRequest，assemble 后复用 activate/drive/wait，返回本批新 ID/逆序清理/复用信息；也推进其他已入队工作，无 IO | 无 TOML 的真实互调通过 |
| B08 Kernel::stop_batch | 只处理回执的新 ID，逆序逐项报告，不停复用者或外部消费者；单实例 stop(id) 不变，历史淘汰仍失败，可重试 | 原有局部停止/跨 Kernel 覆盖保留 |
| B09 PluginManager 及穿透/旧配置运行入口 | 当前源码、导出、示例和当前 README 中移除；历史记录不改写 | 不再存在第二个公共运行 owner |

### 状态入口与值流核对

| 状态/事实 | 产生或修改入口 | 观察与约束 |
| --- | --- | --- |
| 编译制品及目录来源 | install / register 都经同一私有插入协议；load_packages 只是逐项 register | 唯一 State.artifacts，不存在目录表同步或 Kernel 被替换后悬空的第二个 owner |
| 实例及工作 | 既有 activate/submit/stop/故障路径；新 enable/stop_batch 委托这些入口 | 实例快照、能力句柄和原驱动语义不变，回执不替代运行态 |
| 宿主输入 | 应用构造 AssemblyRequest，或可选文档解析并转换 | 文档值不自动授权整个已安装集合；选中候选才启动，已生效绑定不跟随后续安装重选 |
| 调用结果与关闭 | Operation 完成与 EnabledPlugins 回执 | 丢等待不取消已提交工作；Drop 不调用 guest stop；部分失败不假称全局清理完成 |

身份链仍为：清单 id/version → 明确目录登记的 ArtifactId → 请求中的候选实例/绑定 → 返回的 Kernel 代际 InstanceId → 能力句柄/批次回执。目录名、包身份、实例名、能力名不互相代替。

## 实际验证

主代理在测试代理结束后独立运行，以下全部退出 0：

- `cargo test --workspace --locked -j2`：**5 单元 + 87 集成 + 1 SDK 生成 doctest**，无失败/忽略。管理测试为 21 条；原 18 条未删，用例净增 3。
- `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings`。
- `cargo fmt --all --check`、独立 guest workspace 的 `cargo fmt ... --all --check`。
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2`。
- `cargo +1.97.1 check --workspace --all-targets --locked -j2 --target-dir target/msrv-check`。
- 独立 guest Wasm 目标重建和全 targets Clippy `-D warnings`，均带 `--locked -j2`。
- 按 examples README 复制静态清单、编码两份真实目录组件后运行 interaction：输出 **Hello, ADA!**；同一二进制的多配置/相对路径回归仍通过。
- 编码 minimal 组件并运行：输出 **HELLO**，低层入口未被管理层重构破坏。

13 项最终命令日志及状态前缀：`/tmp/kernel-boundaries-final-`。环境自带 rustfmt nightly 专属/弃用选项警告不影响最终格式检查结果。

### 新边界证据

- 无 RuntimeConfig 和 roots，仅路径列表登记成功、零实例；缺 roots 文档可解析，但主动请求转换报 EmptyRoots。转换不会读取尚未登记但磁盘存在的包。
- 两次相同清单裸 install 返回不同 ID、目录查询为空；随后同身份目录登记成功、查询只命中该目录制品。
- 目录重复身份即使组件非法、制品额度已满，仍先报 DuplicatePackage；坏组件登记不占制品名额，之后正常裸安装能使用该名额。
- 不构造 RuntimeConfig，用真实 forward 组件、AssemblyRequest 和统一 Kernel 完成调用；提供者日志、计数变化证明真实跨组件执行，批次停止顺序及 Ended 状态被断言。
- 原有回滚/旧提供者、逆序停止、HasConsumers 局部失败与重试、跨 Kernel 回执、历史淘汰、丢 future 后驱动及低层取消覆盖仍保留。

### 联调过程说明

最初测试迁移有 helper 被局部变量遮蔽的 E0618，及三处 edition 相关格式差异，均由测试子代理修复后重新独立验收。格式收尾时子代理还误执行了 Git 文件恢复；已从当时 jj 工作副本快照恢复。主代理对照快照确认最终差异仅三处宏格式和测试函数改名，再复跑全库验证，没有发现改动丢失；该版本操作不属于允许的子代理流程。

## 限制与取舍

- 包查询现在从制品记录派生，按制品数线性查找，避免额外索引的一致性成本；默认制品限额 64，未做大规模性能基准。
- 仅 Linux 实际执行；未新增 Windows/macOS 运行或并发外部 IO 证据。没有新增空路径/空加载列表、成功目录登记后再裸安装、多个身份反序排序的专门边界用例；部分语义由代码检查及已有用例支撑，不声称所有组合均已实测。
- 保留同步 IO/编译、软 deadline、可信稳定本地路径、无双文件原子快照/签名及无制品卸载等既有原型边界。输入文档聚合字段不等于整个应用必须采用该配置系统。
- 没有扩展业务方法类型化、插件自定义配置、OS 权限、市场/下载、持久数据库、事件/hook 或热重绑。

本轮为已确认的公共 API 破坏性调整：外部使用旧 PluginManager 的代码需要按 README 迁移；不宣称源码兼容。父层历史与依赖不变，本地 change 为 `ylwmlvto`，最终 commit ID 由交付消息汇报；未推送。
