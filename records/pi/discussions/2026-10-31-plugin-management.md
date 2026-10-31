# 目录插件包与运行时管理

日期：2026-10-31
状态：2026-11-01 完成实现及独立验证；产品与示例由主代理编写，全部测试由子代理编写。实际结果与遗漏见对应完成报告。

## 背景与确认

- 用户接受静态声明负责发现与装配、trait 负责实现，不新增运行时 `describe()` 或声明宏。
- 新增可嵌入的包加载／管理层；插件名单、实例、授权候选、启用根和显式提供者选择来自运行时数据，不再在 interaction 源码中指定两个插件。
- 用户确认独立讨论与完成报告，及“读取并登记”范围：只读已有目录包并在内存登记，不复制、删除包，不创建持久化安装数据库。
- 实施起点 jj 工作区干净，change `vssqmlso`，父提交 `e82fe719`。保留父层原有依赖升级，不整理无关历史、不推送。

## 参考与取舍

- VS Code、Zed 将可发现的贡献放在静态描述中，具体行为由代码实现。
- OSGi Declarative Services 的构建期注解生成组件 XML，Qt 允许不加载插件读取元数据：代码侧作者体验与静态发现可以并存。
- CLAP 的工厂函数描述查询也可行，但需要加载并执行库级入口，不能当作零执行发现。
- 本轮先复用已有 `Manifest`、serde/TOML、thiserror、标准库文件 IO、Kernel 安装/装配/生命周期，不引入新依赖或预先自建代码生成框架。
- 声明不是授权，也不证明业务实现履约；没有 WASI IO 权限授权或新增沙箱机制。

## 实施契约

### 包与登记

- 每个包目录固定为 `plugin.toml` 与 `plugin.wasm`，后者必须为既有 WIT ABI 的组件，不接受 core module 或其他文件名回退；其他文件忽略。
- 目录名不代表插件身份；唯一身份为清单的 id 与精确 version。同身份重复登记拒绝，不替换；不同版本可并存，没有最新版本选择或刷新 API。
- 登记同步读取、校验并调用现有 `Kernel::install`，不实例化或启动 guest；成功后持有已读取的声明与组件副本，文件后续修改不影响它。
- 清单和运行时配置各限制为 64 KiB，组件按所属 Kernel 的 `max_component_bytes` 限长读取（最多 limit+1 判断超限），只读普通文件。
- 不承诺两文件原子快照、签名、跨进程文件锁或抵御恶意文件替换；宿主提供可信、稳定的本地路径。符号链接按操作系统规则处理，不宣称文件系统沙箱。
- 单包登记失败不增加登记条目；批量登记逐项尝试、报告成功与失败，不保证回滚已成功条目或已编译制品。无磁盘写入。

### 运行时配置

- TOML 使用现有 serde/TOML 解析且拒绝未知字段；提供包路径 `packages`、新实例候选 `instances`、启用根 `roots` 和旧实例授权 `allow_existing`。
- 新候选以实例名引用精确包身份 `{ id, version }`；bindings 以依赖 alias 指定候选或已授权旧实例的名字，不使用短暂数字 ID，不猜包名、不选最新、不静默回退。
- `instances` 是允许按需启动的候选，不意味着全部启动；已登记但未授权的包不参与选择。`allow_existing` 只接受当前 Running 实例名，重复项去重。
- 显式路径列表，不扫描父目录或相邻目录，不自动下载安装。配置文件路径入口将相对包路径解析为相对于该文件父目录；内存解析后的相对路径按调用时工作目录解释。
- 配置可重复应用于新的启用请求，但不重绑、替换已有实例；计划是快照，不是预约。

### 管理、驱动与收尾

- 管理器拥有 Kernel 和登记目录，提供只读／可变 Kernel 访问以保留既有 submit/poll/drive 和低层显式绑定入口；内核继续是唯一运行状态所有者。
- 包 IO 与编译同步；异步 enable/stop 便捷层仅在宿主轮询 future 时推进现有 Kernel，不创建线程或绑定执行器。另提供纯规划入口，宿主可使用低层 activate 与 Operation 的完整驱动／取消契约。
- enable 成功返回本批新实例的名称/ID、逆拓扑停止顺序和实际复用 ID。失败复用已有批次回滚；旧提供者不由新批接管。
- stop 逐一尝试本批新实例的逆初始化顺序并报告每项结果，拒绝停止有外部消费者的提供者，不级联、不停止复用实例；可按原记录重试，已清理历史不伪称成功。
- Drop 不执行 guest stop、不删除磁盘文件。丢弃已经提交工作对应的便捷 future 不取消内核工作；宿主仍需推进并通过实例快照恢复管理。便捷返回记录不是唯一资源 owner。

## 验证计划

- 子代理先只读审查测试契约，再独占相关测试文件和必要夹具；所有测试不得由主代理编写。
- 真组件证明任意路径/名称与运行时配置驱动、授权范围、严格覆盖、缺失/歧义、精确多版本、旧实例复用、失败回滚和局部停止。
- 使用提供者可观察日志/计数证明跨组件调用，不将 echo 回显当互调证据；静态登记不得产生实例。
- 核对普通文件、大小/编码/配置/ABI 错误、重复登记、快照、批量部分成功以及 Drop/取消边界。
- 迁移 interaction 为配置文件及调用参数入口，不保留另一条硬编码插件名单装配路径；独立插件示例保留。
- 主代理独立复跑 workspace 测试、Clippy、fmt、rustdoc、MSRV 和真实示例；完成报告记录实际覆盖与遗漏，验证完成后创建本地 jj 提交。

## 实际收敛与验收

- 包管理由 `src/management.rs` 及其 config/package 子模块承担，继续使用同一个 Kernel；未新增依赖、WIT 变更或 SDK descriptor。
- `RuntimeConfig` 与 `PluginManager` 支持目录包登记、纯规划和异步启停；批量登记及停止均以逐项报告表达部分失败。
- interaction 已迁移为配置文件与调用参数入口；同一宿主二进制用两份不同实例名／绑定配置和相对配置路径实际运行成功，无旧组件目录入口回退。
- 主代理独立全量验证：5 单元、84 集成、1 SDK doctest 通过；Clippy -D warnings、fmt、rustdoc -D warnings、Rust 1.97.1 all-targets 检查通过。独立 guest 重建和组件编码后，interaction 输出 Hello, ADA!，minimal 输出 HELLO。
- 未进行多平台运行、性能或完整安全审计；同步 IO／编译、稳定本地路径前提和缺失的组合测试如实列于 [完成报告](../reports/2026-10-31-plugin-management-report.md)。

## 参考

- https://docs.osgi.org/specification/osgi.cmpn/8.1.0/service.component.html
- https://doc.qt.io/qt-6/qpluginloader.html#metaData
- https://zed.dev/docs/extensions/languages
- https://code.visualstudio.com/api/references/extension-manifest
- https://github.com/free-audio/clap/blob/main/include/clap/factory/plugin-factory.h
