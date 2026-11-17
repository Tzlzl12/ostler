# 包发布一致性方案

日期：2026-11-17。
状态：已批准并实现；Linux 针对性测试与实际场景通过，macOS / Windows 未实测，不视为跨平台验收完成。结果与限制见阶段报告。
来源：[十五项清单第 6 项](2026-11-17-library-improvement-list.md)。
正式条目：[003](../../pi/todos/003-package-publication-consistency.md)。
阶段报告：[实现与验证结果](../reports/2026-11-17-package-publication-consistency-report.md)。

本文统一替代原提案与追加修订。旧提案及调研过程保留在本地提交 a179fbec0264、c481476d8af1；不再同时保留普通 rename 与严格 no-replace 两套推荐。

## 一、结论

采用“同父目录暂存完整包，严格禁止覆盖地发布到新目录”。

- 保留 `PluginPackager::package(input, directory)`、`PackagedPlugin` 和固定 `plugin.wasm` / `plugin.toml` 格式。
- 取消原地覆盖：任何已有目标均拒绝；更新时由调用者选择另一个新目录。
- 复用 `tempfile` 管理暂存；用私有平台适配调用严格 no-replace 原语，不以“先检查再普通 rename”承担正确性。
- 不新增包存储系统、current 链接、备份回滚或部署管理器。不自动更新 plugins.toml、PackageRef 或运行实例。
- CLI 和维护示例只迁移受影响的调用，不开展 CLI 功能建设。

用户已以“可以，开始实现”批准取消覆盖、取消 CLI 默认输出到 `.`、增加 packaging 专用可选依赖及下述平台边界。实施同时纳入末次审阅：维护工具用 create_dir 原子占用新根目录、create_new 写索引；整包改名成功后只解除临时清理责任，不设计成功后清理告警。

## 二、问题与责任边界

`src/package/build.rs` 当前先覆盖组件、再写外部清单。虽然元数据、编码和大小错误发生在写入前，第二次写入的 IO 失败仍可能留下半更新。

本次解决的是“生成完整单包并安全发布”，不是“旧路径无缝升级”。旧包由不修改、不移动来保护，而不是依靠失败后恢复。

现有 collection 索引已记录 path、manifest、digest；PackageRef 是声明快照，准备阶段验证组件摘要及嵌入清单。未来若需要切换集合，应优先复用 plugins.toml 这一选择层，另行定义索引发布、写者协调、快照读取和旧包保留期；本次不扩大到该功能。

## 三、对外契约

### 目标路径

- `directory` 就是最终包目录；不自动追加 dist、插件名、版本或随机目录。
- 已有有效包、空目录、普通文件、有效或悬空符号链接，包括 `.`，一律拒绝；保留无关文件及目标对象。
- 预检使用不跟随末端符号链接的元数据检查，只用于早失败；提交原语才是拒绝覆盖的最终保障。
- 输入和生成物校验通过后才创建暂存输出。允许创建缺失父目录；失败后可能留下空父目录，不递归清理调用者目录树。

### 成功、失败及并发

- 成功返回时，两文件已完整写入、必要句柄已关闭，最终目录可按现有加载协议消费。
- 在受支持的本地文件系统和稳定父路径下，准备或提交失败不修改既有目标；未成功提交的本次暂存包不成为最终目录。
- 多个正常发布者竞争同一新目标时，最多一方提交成功，其余收到目标已存在错误；失败方只清理自己的暂存内容，不把另一方的包当作本次结果返回。
- 整包目录改名成功后没有另一份临时包需要删除，只解除 TempDir 清理责任并返回；不新增成功结果中的清理告警结构。
- 临时目录清理尽力执行。主错误保留；清理失败附带清理错误及残留位置，不扫描删除其他临时目录。
- 进程异常终止可能留下暂存目录；若终止发生在提交之后但返回之前，最终包可能已经完整发布。这不是可回滚的函数返回事务，也不承诺重试幂等。

### 保证边界

不承诺断电持久性、NFS/SMB 等网络文件系统的统一失败语义、跨盘复制发布、恶意父路径替换防护、任意并发删除/修改目录、原地热替换或运行实例升级。no-replace 解决的是目标占用竞争，不等于文件系统沙箱。

## 四、实现选择

### 可复用组件

| 职责 | 选择 | 原因 |
| --- | --- | --- |
| 暂存目录、唯一命名、生命周期 | tempfile | 复用成熟能力，不自写随机命名和清理框架 |
| Linux / macOS 严格发布 | rustix 对应平台 rename API | 使用现成系统接口封装，不自行声明 Unix FFI |
| Windows 严格发布 | windows-sys 的 MoveFileExW 绑定 | 使用官方 API 绑定；不设置替换或复制标志 |
| 编码、校验、结果与观察 | 项目现有 PluginPackager / Manifest / StageGuard | 不引入第二套打包入口或运行时状态 |

新增依赖仅由 `packaging` feature 启用，平台依赖用 target 条件限制；普通运行内核不因打包能力引入它们。具体版本沿用仓库兼容版本与锁文件，不随意升级无关依赖。

不采用 renamore 作为默认依赖：它的严格入口证明该能力可薄封装，但 0.3.2 含 C 编译/链接探测及 musl 分支；这里优先复用系统绑定做局部适配，避免额外构建探测。2023 年最后发布本身不是缺陷证据。也不采用 atomicwrites 解决两文件事务，它的单位是单文件。

### 平台策略

- Linux：`renameat2(..., RENAME_NOREPLACE)`。
- macOS：通过 rustix 的 Apple rename 支持使用排他标志，不能误用普通替换语义。
- Windows：`MoveFileExW(..., 0)`，路径转换拒绝内嵌 NUL，遵守 Windows 路径与句柄规则，不设置 `REPLACE_EXISTING` 或 `COPY_ALLOWED`。
- 其他目标或不支持所需操作的内核/文件系统：可识别的不支持情况返回 PublicationUnsupported；含义不唯一的底层错误（如 Unix EINVAL）保留原始 IO 原因，不冒充能力探测。禁止退回普通 rename、逐文件覆盖、删除目标或跨盘复制。

支持目标为 Linux、macOS、Windows 的本地文件系统；每个平台需要实际验证后才标记验收通过。Windows API 名称或包装库文档不能充当所有文件系统原子性与持久性的证明。

### 文件归属

- `src/package/build.rs` 继续拥有校验、打包流程和公共错误。
- 严格目录发布的平台适配放在 `src/package/` 下私有模块，仅负责一次 no-replace 操作及平台错误归一化，不进入公共导出。
- 不改 collection / registry 的加载协议，不新增 Manager、事务 trait 或通用文件系统抽象。

## 五、执行流程

1. 只读检查目标；已有对象立即报错，其他真实 IO 错误不当作不存在。
2. 复用当前输入读取、元数据解析、组件编码、嵌入清单比对、大小限制及 TOML 序列化。
3. 在目标父目录内创建唯一暂存目录，保证暂存与发布目标同文件系统。
4. 完整写入两文件并关闭写入句柄；在提交前落实最终权限。Unix 权限遵守普通新建目录/文件与 umask 的约定，Windows 遵守父目录 ACL 继承；不得意外把临时目录默认私有权限作为交付权限，也不得强制扩大用户权限。
5. 调用私有严格发布适配，一次提交整个目录。目标竞争失败不重试覆盖。
6. 成功后解除已发布内容的临时清理责任，返回既有 PackagedPlugin。提交之后不执行决定发布成功与否的必要写入。
7. 失败时显式尝试清理自有暂存目录；保留主错误，必要时附带残留路径和清理错误。

不为断电保证引入 fsync 协议；关闭句柄与数据落盘是不同保证，不混称。

## 六、错误与 tracing

按调用者能采取的行动组织错误，而不是每个内部步骤建一种公共类型：

- 目标已存在：调用者选择另一个目录；路径可程序化获取。
- 发布能力不支持：调用者选择受支持的环境；不得静默弱化保证。
- 其他 IO：复用现有路径与 source 上下文，错误信息明确是在读取、写入还是提交阶段；提交错误应能定位目标与暂存位置。
- 原有元数据、编码和大小错误保持其意义。
- 清理失败不替换主错误；错误上下文携带残留位置与清理原因，不仅依赖日志才能发现。

复用现有 StageGuard 记录打包结果。正常失败经 Result 返回，不新增 println/eprintln，也不在多层重复打印同一错误；清理失败保存在主错误上下文，不增加成功后清理告警。

## 七、调用迁移

| 范围 | 迁移内容 |
| --- | --- |
| CLI args / commands | `--out-dir` 改为必填新目录，取消 `.` 默认值；保留成功路径输出和失败退出约定 |
| examples/prepare_plugins.rs | 接受显式新交付根目录，以 create_dir 原子占用，已有根目录拒绝；索引用 create_new 写入，不覆盖交付物；失败可留下部分生成结果，下次换新目录，不承诺集合事务或自动续写 |
| tests/library_examples.rs | 成功与大小拒绝场景使用隔离的新目标；已有目标拒绝单独覆盖，不把旧大小错误优先级硬保留 |
| tests/client_generation.rs | 迁移打包目标，不改变客户端生成行为 |
| README、API 注释、示例维护说明 | 明确新目录、失败边界、权限、平台限制及维护命令 |

实现前重新用 LSP 核对调用者；历史调研找到定义之外 7 个调用点，不能用旧列表替代最新引用检查。普通示例继续消费固定交付物，不现场构建 guest，不移动用户保留的 mod.rs 结构。

## 八、验收与实施顺序

### 实施顺序

1. 先落实公共契约、依赖边界和私有发布适配，再接入 PluginPackager。
2. 在同一逻辑交付中迁移全部调用者、回归和使用说明，不保留旧覆盖兼容入口。
3. 完成改动后统一执行针对性验证；记录各平台实际结果，更新条目和报告，再组织本地提交。不推送。

### 必须验证

- 成功包的外部清单、嵌入清单一致，实际加载/准备路径能够消费组件。
- 已有有效包、空目录、普通文件、有效及悬空 symlink 均被拒绝，内容和无关文件不变。
- 无效元数据、编码及大小失败不发布最终包。
- 确定性构造第二文件写入失败、提交失败和清理失败，验证最终路径、原始错误及残留上下文；不依赖磁盘写满或当前用户权限猜测。
- 在预检后创建目标、两个发布者竞争同一目标：最终无覆盖，且两文件来自同一胜出者；使用屏障或明确阶段控制，不用 sleep 猜时序。
- 不支持与跨文件系统错误不会走复制/普通 rename 降级。
- 检查最终权限和 Windows 写入句柄关闭；实际运行 CLI 成功/目标存在场景，以及维护工具的新目录生成场景。
- Linux、macOS、Windows 分别运行窄范围发布验证；未运行的平台明确列为未验收，不能以交叉编译代替运行证明。

优先利用现有测试。仅为真实失败边界增加隔离回归；局部测试控制不得扩张公共 API 或引入通用文件系统框架。Cargo 统一通过 scripts/cargo-safe 执行。

## 九、成熟实现调研与依据

| 来源 | 已核对事实 | 本方案采用 / 不采用 |
| --- | --- | --- |
| uv | 完整目录进入独立 archive store，再创建指向它的引用；Unix symlink / Windows 引用文件 | 采用内容与选择分离的思路，不复制缓存管理、锁和 store |
| Deployer | 新 release 准备完成后替换 current 链接，部分环境有非原子降级 | 不引入 current，不采用降级；链接替换不等于多次路径读取的版本快照 |
| rustup | 备份旧文件/目录，失败时尝试逆序回滚，回滚错误会记录 | 不用尽力回滚冒充旧包始终可用 |

源码与 API：

- [uv Cache::persist / create_link](https://github.com/astral-sh/uv/blob/main/crates/uv-cache/src/lib.rs)、[uv 文件系统辅助](https://github.com/astral-sh/uv/blob/main/crates/uv-fs/src/lib.rs)、[缓存并发边界](https://docs.astral.sh/uv/concepts/cache/#cache-safety)。
- [Deployer 维护者说明](https://deployer.org/blog/atomic-symlinks)、[rustup Transaction](https://github.com/rust-lang/rustup/blob/main/src/dist/component/transaction.rs)。
- [Linux renameat2](https://man7.org/linux/man-pages/man2/rename.2.html)、[Rust rename](https://doc.rust-lang.org/std/fs/fn.rename.html)、[Windows MoveFileExW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)。
- [tempfile TempDir](https://docs.rs/tempfile/3.27.0/tempfile/struct.TempDir.html)、[Builder 权限](https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html)、[依赖元数据](https://docs.rs/crate/tempfile/3.27.0/source/Cargo.toml)。
- [rustix renameat_with](https://docs.rs/rustix/1.1.6/rustix/fs/fn.renameat_with.html)、[renamore 版本与契约](https://docs.rs/crate/renamore/0.3.2)、[其构建脚本](https://docs.rs/crate/renamore/0.3.2/source/build.rs)、[目录测试](https://docs.rs/crate/renamore/0.3.2/source/src/tests.rs)、[Windows 实现](https://docs.rs/crate/renamore/0.3.2/source/src/windows.rs)、[atomicwrites](https://docs.rs/atomicwrites/0.4.4/atomicwrites/)。

注意：Deployer 文章将跨盘复制降级归于 rename 不严谨，系统 rename 会报跨设备错误；本方案以系统 API 为准。uv 的受控命名空间及锁是其整体契约，Windows 首次引用文件创建也不能被当作所有路径均原子的证据。

## 十、已验证与未验证

此前网上调研运行过一次 Python/ctypes 探针，直接调用当前 Linux libc renameat2：5 类已有目标均 EEXIST 且原状保留；16 轮双写者竞争均一成功一 EEXIST，最终两文件来自同一胜出者。临时输出已清除。

上述结果只证明当时本地 Linux 系统调用场景，不是 Rust 封装或 macOS/Windows 验收，不是断电测试。实施授权后的运行验证以阶段报告新增结果为准，不将研究探针冒充功能验收。

## 十一、实施落地

本方案及末次审阅已落实为库、CLI、维护工具与必要说明；公开签名和两文件协议不变，旧覆盖路径已移除。Linux 的针对性回归、真实 CLI guest 调用、维护生成及权限场景通过；默认不启用 packaging 的库检查通过。macOS / Windows 运行验收仍未完成，详见[实现报告](../reports/2026-11-17-package-publication-consistency-report.md)。本次只创建本地提交，不推送。
