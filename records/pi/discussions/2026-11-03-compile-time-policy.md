# 编译期行为策略入口

日期：2026-11-03
状态：实现及主代理独立验收已完成（2026-11-04）；交付范围为本地，不推送。

## 背景与已确认决策

- 保留 Rust 函数构造行为策略，另增 `kernel::behavior_policy!("host-policy.toml")`。
- 文件在编译期读取、解析、校验；错误导致编译失败。不是 include_str 后运行期解析，也不要求宿主编写 build.rs。
- 独立 `kernel-policy-macros` 过程宏 crate 负责输入适配和生成，由 kernel 重导出；不依赖 Wasmtime，不增加运行 owner 或第二套权限执行机制。
- const fn 不能读文件，现有 TOML 库不是 const；不为此另写常量解析器。包含路径集合的 BehaviorPolicy 仍在运行期构造，实例代际授权仍由就绪后的 Kernel::grant_existing 执行。
- 主代理编写产品、示例和文档；全部测试由子代理编写。独立记录与本主题报告已获确认。本轮起点为干净 change vmxyruys / 4593ad0c，父 c501a7a96453；验证后本地提交，不推送。

## 输入与操作契约

1. 策略文件使用 TOML，仅映射现有授权：config_read、dependency_start、existing_instances 为 bool；package_loading 为 bool 或目录字符串列表。true 为全部显式目录，false/空列表为不授权，列表只授予列出目录；缺省全部拒绝。未知字段、错类型、坏语法及空目录字符串在编译期拒绝，不接收运行参数或具体实例 ID。
2. 宏接受一个字符串字面量路径，可有尾逗号。相对源文件路径按调用包的 CARGO_MANIFEST_DIR 解析，不按 src 目录或运行期 cwd；绝对源路径可显式使用。缺文件、非普通文件、非 UTF-8 或超过 64KiB 均编译失败。
3. 目录授权字符串原样生成到函数调用，不按构建机器的文件系统探测/绝对化。相对目录仍在 Kernel 构造时按运行期 cwd 固定，与 allow_package_directory 一致，不宣称路径沙箱。
4. 用 syn 解析宏输入、serde/TOML 解析文档、quote 生成 Rust 字面量与调用，复用成熟实现。生成代码只调用 BehaviorPolicy::default 和既有 allow_* 方法；不重新实现运行期权限判断。字符串必须安全转义。
5. 以 macro_rules 的 $crate 桥接类型和隐藏过程宏，保持重命名依赖、间接重导出及包自身示例可用。生成的匿名 include_str 常量仅用于编译依赖跟踪，使策略文件变化触发 Cargo 重编译；运行二进制不再读取策略源。
6. 宏生成后可继续调用 allow_* 累加权限，不能通过追加方法收窄既有权限。运行用户配置仍不能自行授权行为，旧六项参数/可选许可及 Kernel 驱动生命周期不变。
7. 读取和编译要求稳定、可信的宿主构建输入；不承诺并发替换源文件的原子快照、运行期策略热更新或动态撤权。

## 归属与最小变更

- 新增 policy-macros/Cargo.toml、src/lib.rs：仅编译期策略适配。root workspace 注册并依赖该 crate，根库重导出宏；SDK 不依赖它。
- 现有 policy.rs 保留运行授权所有权，更新来源说明而不加入 TOML 运行期解析。
- interaction 示例改用实际策略源文件，保留相同授权及现有运行配置；README 更新双入口与源路径/运行路径区别。
- 正式测试覆盖编译失败、实际 Cargo 文件重建、重命名/重导出、删除源后直接运行旧二进制、真实组件行为及旧回归。不把微型编译实验当成产品验收。

## 实施前机制证据

测试代理在 target/policy-macro-exp 进行了独立编译实验（不是产品/真实 TOML 验收）：syn::Path 能处理 $crate 桥接；重命名及间接重导出正确。生成 include_str 后，dep-info 包含策略路径；仅修改策略源为非法会使下一次 Cargo build 失败，改回合法值后输出更新。使用 root 磁盘 target、Cargo 串行 -j2，未改项目产品。

## 验收范围（已执行，结果见完成报告）

- 正式 TOML 类型/缺省/诊断、字面量转义和文件边界。
- 真正的 kernel 宏在直接、重命名、间接重导出消费端编译，且不需要 build.rs。
- 仅改源文件即重新编译、非法值不沿用旧构建、源删除后旧二进制可直接运行但新构建失败。
- 与函数入口的真实行为一致，默认拒绝、函数追加、目录范围、自动依赖/Existing 权限及生命周期旧回归。
- workspace 测试、Clippy、fmt、rustdoc、MSRV 与独立示例实跑；实际结果和缺口写入本主题完成报告。

## 最终收敛

- 宏是可选编译期入口，函数构造、原运行策略和运行配置保持不变；不要求宿主 build.rs。仅新增适配 crate，不新增运行 owner。
- 实际使用现有 syn 3/quote/serde/TOML，根锁文件只增本地宏包；静态消费端锁文件的注册表版本均为根锁子集。
- 正式 9 项新增测试覆盖真实 kernel 宏及 record/count 互调、重命名/间接重导出、编译错误和文件重建/删除；2048 目录仅声明编译成功，不冒称逐项授权或性能测试。
- 主代理独立全量验证通过：5 单元、128 集成、1 SDK doctest；Clippy/fmt/rustdoc/MSRV 和正式独立 guest 示例均成功，interaction 为 Hello, ADA!，minimal 为 HELLO。
- 测试全部由子代理维护。已纠正测试中的诊断期待和目标文件/锁文件顺序，不为测试问题修改授权语义。
- Linux 以外、构建期并发文件变更、精确大小边界等未验证项及路径/const/动态授权限制见[完成报告](../reports/2026-11-03-compile-time-policy-report.md)。
