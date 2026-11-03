# 编译期行为策略完成报告

任务日期：2026-11-03；独立验收：2026-11-04。

## 实现

- 新增 `kernel::behavior_policy!("host-policy.toml")`，不要求宿主编写 build.rs；编译期读取、解析、校验 TOML，错误以编译诊断返回，不 panic 或回退放行。
- 保留 Rust 函数入口。宏生成的代码仅调用 `BehaviorPolicy::default` 与现有授权方法，仍由原策略和 Kernel 执行权限判断，不增加 Manager、运行配置字段或运行时解析器。
- 新增轻量 `policy-macros` crate，复用 serde/TOML、syn 3、quote；根锁文件仅增加本地宏包和依赖关系，没有升级第三方包或新增第三方包版本。SDK 不依赖宏包，宏包不依赖 Wasmtime。
- 源相对路径按调用包的 Cargo.toml 定位；目录授权字符串原样保留，仍在 Kernel 构造时按运行期 cwd 固定。输入限普通 UTF-8 文件、64 KiB；未知字段、非法类型和空目录编译失败。
- `$crate` 桥接及 mixed-site 局部变量保持重命名/重导出卫生性，quote 负责字符串转义。目录生成使用平坦数组循环，避免构造深长调用链。
- 匿名 `include_str!` 常量只建立编译输入依赖；改策略需重新构建，已构建二进制不再读源。动态代际授权仍使用运行期 `Kernel::grant_existing`。
- `interaction` 改用 `examples/host-policy.toml`，保持原有三项授权及 Existing 拒绝；运行参数仍由 runtime.toml 提供。

主要文件：`policy-macros/{Cargo.toml,src/lib.rs}`、根 Cargo 文件、`src/lib.rs`、`src/kernel/management/policy.rs` 注释、`examples/{host-policy.toml,interaction.rs,README.md}`、根 README、`tests/compiled_policy.rs` 和 `tests/policy-fixtures/**`。产品/示例/文档由主代理编写，全部测试和消费端夹具由子代理编写。

## 复核与证据

| 项目 | 契约与实际证据 |
| --- | --- |
| P01 宏准入 | 单字符串字面量，可尾逗号；非字面量编译拒绝，入口保持普通 BehaviorPolicy 返回值。 |
| P02 编译输入 | schema/IO/大小错误均编译失败；真实消费者验证未知字段、错类型、坏语法、空目录、缺文件、目录源、坏 UTF-8、超过 64 KiB，不依赖 OS 的完整错误文案。 |
| P03 唯一运行权威 | 生成代码只调用既有方法；policy.rs 仅改注释。默认、false、空列表和全部授权与函数入口对照，未复制运行权限判断。 |
| P04 目录与转义 | 精确目录、不相关目录拒绝、追加目录和 all 不被后续方法收紧有实际 Kernel 断言；引号、反斜杠、换行、Unicode 与独立 Rust 字符串期望对照。 |
| P05 授权与调用 | 真实 record/count 证明自动依赖授权后的跨组件调用；未授权自动依赖拒绝。宏 all-existing 不调用 grant_existing 也能复用；精确 grant_existing 仍须宿主执行。 |
| P06 跨 crate | 实际 kernel path 依赖的重命名消费端及只依赖 facade 的间接重导出消费端构建/运行通过，无宿主 build.rs；源文件按消费端 manifest 定位。 |
| P07 重建与删除 | 同一 target 仅改策略源为非法使 build 失败，旧 binary 字节/mtime 不变；恢复合法授权后输出由 config-denied 变为 config-io；删源后旧 binary 仍运行，新 build 失败。 |
| P08 边界不变 | 运行配置依然拒绝行为授权/ID 字段；原六项参数、许可、Kernel/Operation/装配/生命周期未修改，旧测试全部回归。 |
| P09 较长输入 | 2048 个不同非空目录、总量小于 64 KiB 的合法文档编译通过；不把这一检查当逐项目录权限验证或性能基准。 |
| P10 依赖和目标 | cargo tree 确认宏包无 Wasmtime、guest SDK 无宏包；三个静态消费者锁文件的注册表包版本均为根锁文件子集，没有额外离线下载要求。 |

测试修正：先前错误期待 untagged 类型诊断为 invalid type、宏字面量准入诊断为 expected string literal，已按真实诊断修正；另修复 scratch 在写目标源前生成锁文件的顺序、TOML 路径转义及未用常量。未为这些测试问题改变产品语义，也未放宽重建/真实互调断言。

## 主代理独立验证

以下命令均退出 0，日志前缀 `/tmp/kernel-policy-final-`，16 项状态在 `/tmp/kernel-policy-final-status.tsv`：

- `cargo test --workspace --locked -j2`：5 单元、128 集成（新增 9 项）、1 SDK doctest；无失败或忽略。
- `cargo clippy --workspace --all-targets --locked -j2 -- -D warnings`。
- 根及独立 guest 的 `cargo fmt ... --all --check`；三个静态消费端 fmt 检查。
- `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked -j2`。
- `cargo +1.97.1 check --workspace --all-targets --locked -j2 --target-dir target/msrv-check`。
- 独立示例 guest Wasm 目标构建及 Clippy，三个 componentize 编码命令。
- 实际运行 interaction 输出 `Hello, ADA!`，minimal 输出 `HELLO`，未使用测试 guest 替代正式示例。
- 宏 crate 及 Wasm SDK 的正常依赖树检查。

rustfmt 仍显示环境配置中的 nightly-only/弃用选项警告，检查本身成功。未改 SDK/WIT、CLI、旧测试/夹具及独立 guest 锁文件。

## 已知边界

- 仅 Linux 实跑；未运行 Windows/macOS/实际跨平台构建。MSRV 为 workspace/all-targets 编译检查，外部消费者执行测试使用当前默认工具链。
- 不承诺构建期间并发替换文件的原子快照；source UTF-8 路径、权限错误、符号链接变更和恰好 64 KiB 的接受边界未专项验证。
- 编译校验不证明目标机器目录存在、可访问或可加载，Kernel 仍执行运行期路径/限额校验。目录授权不是 OS 沙箱。
- 策略对象仍正常运行期构造，不支持 const BehaviorPolicy 对象、运行期重载或动态撤权；后续 allow 方法只追加，具体实例代际仍运行期授权。
- 无性能基准、恶意文件系统替换防护或完整安全审计；本轮不重做 runtime.toml 格式、不添加发现/下载或插件业务参数。

讨论记录：[编译期行为策略](../discussions/2026-11-03-compile-time-policy.md)。
