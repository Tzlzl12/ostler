# 包发布一致性方案

日期：2026-11-17。
状态：用户已同意研究“失败不破坏旧包”，本文件为具体方案；新目录发布及停止原地覆盖尚待确认，未授权修改当前覆盖契约或开始实现。
对应原建议：[十五项清单第 6 项](2026-11-17-library-improvement-list.md)。
正式条目：[003 包发布一致性](../../pi/todos/003-package-publication-consistency.md)。
补充状态：已完成网上源码调研，见文末“成熟实现调研与修订建议”。建议将提交原语由普通 rename 加预检升级为严格 no-replace；仍是待批准方案，未修改库行为或新增依赖。

调研报告：[本阶段报告](../reports/2026-11-17-package-publication-consistency-report.md)。

## 目标与当前事实

目标：打包失败不能破坏原有可用包。新包只有完整准备好之后才出现在最终目标位置，不对外声称失败回滚绝不会失败。

`src/package/build.rs:111-116` 当前直接覆盖 `plugin.wasm`，再写 `plugin.toml`。元数据、编码和大小校验已在写入前完成，但 IO 失败仍可能留下部分更新；公共注释已明确这一限制。现有大小拒绝测试不能代表写入期间的失败也安全。

当前还承诺输出恰好进入调用者指定目录、允许覆盖这两个文件、不碰无关文件。CLI 的 `--out-dir` 默认 `.`；维护脚本也重复向固定示例目录打包。这些不能在实施时悄悄改变。

## 关键取舍

| 方式 | 能否满足所选目标 | 结论 |
| --- | --- | --- |
| 临时写好两个文件，再分别 rename 覆盖 | 中间仍有两个不同发布时刻，不构成整包切换 | 不采用 |
| 旧目录移走备份，再把新目录移入，失败时回滚 | 存在路径缺失窗口，回滚本身也可能失败；不能宣称旧包始终可用 | 不作为本方案的安全默认 |
| 完整包写入同级临时目录，一次 rename 到不存在的新目标 | 不修改旧目录，没有需要回滚旧包的步骤；成功目标包含完整两文件 | 推荐，代价是停止原地覆盖 |

标准跨平台 rename 不能直接替换已有非空目录，也不能跨挂载点；不为保留覆盖行为自行实现平台相关目录交换或多文件事务。

## 推荐的库契约

保留 `PluginPackager::package(input, directory) -> Result<PackagedPlugin, PackagingError>` 和包内固定两文件，不另建 Manager 或另一套包格式；改变的是输出覆盖语义：

- `directory` 必须是尚不存在的新包目录，名称由调用者选择，不自动追加 dist、插件名或版本目录。
- 目标已存在时，目录（包括空目录和 `.`）、普通文件及符号链接一律拒绝，不删除、移动或改写目标。增加可机器识别的目标已存在错误，保留路径与底层 IO 上下文。
- 已存在的旧包可继续加载；更新时打到另一个新目录。库不自动切换运行实例、旧 PackageRef 或集合索引。
- 目标预检尽早执行，避免对注定被拒绝的输出进行昂贵编码；输入和生成物校验完成后才创建临时输出。
- 成功返回之前完成所有必要写入、关闭句柄及发布前权限设置；发布后的两文件可按现有加载协议读取。
- 出错时最终新目标不被本次操作发布，旧包不变；临时目录清理尽力执行，清理失败保留原始错误并给出残留位置，不能以清理成功掩盖主要失败。

这是对已有覆盖行为的明确变更，尤其影响当前目录输出。未经确认，不修改现有 API 行为、CLI 参数或维护脚本。

## 实现流程

1. 检查目标路径与既有对象，使用不跟随末端符号链接的元数据检查；已有对象直接拒绝。
2. 保持现有 core 元数据读取、组件编码、嵌入清单一致性及输出大小校验，复用现有逻辑。
3. 在目标父目录中建立唯一临时目录，确保与最终目标同一文件系统；缺失的父目录可在校验后创建，失败时可能留下空父目录，不承诺清除调用者目录树。
4. 在临时目录完整写入两文件，关闭全部写入句柄。发布权限按新建包的约定明确配置和验证，不无意把临时目录默认权限当作新包访问权限。
5. 以一次目录 rename 发布到最终目标；此处是提交点。失败不复制降级、不移走旧包、不重试覆盖。
6. 发布成功后解除临时目录清理，再返回 PackagedPlugin；提交点之后不再执行会把成功发布误报为“未发布失败”的必要文件写入。

临时目录不加入集合，也不供加载器读取。调用者须维持可信、稳定的本地路径，不在打包期间并发编辑同一目标命名空间；本方案不提供抗恶意目录替换的文件系统沙箱，也不将存在性预检描述成无竞争的系统级 no-replace 原语。

## 可复用实现与依赖

- 复用现有 `PluginPackager`、组件编码、Manifest 校验、输出大小预算和 `PackagedPlugin`。
- 建议采用 `tempfile` 管理同父目录临时目录，不自行编写随机命名与清理框架；作为 `packaging` feature 的可选依赖，不扩大普通运行内核依赖。调研版本 3.27.0，MIT OR Apache-2.0，MSRV 1.63；具体加入需随方案批准。
- 不采用 `atomicwrites` 来解决整个包事务：它提供单文件原子写入，不能把两个独立文件自动变成一个提交点。
- 不新增通用事务、备份恢复、后台清理或发布管理器。目录创建/写入/发布及清理失败的错误应区分阶段并保留实际路径与原始原因。

## 兼容迁移范围

核心改动归 `src/package/build.rs`；仅在形成独立发布职责时再拆同目录私有模块，不扩张运行时状态。

- 库和生成客户端测试：新包使用隔离的新输出目录；既有目标保留测试单独验证拒绝与内容不变。调整错误优先级相关契约断言，不降低元数据、大小或加载验证。
- CLI：只做受库契约影响的同步迁移，不新增命令。推荐取消 `--out-dir=.` 默认值，要求显式提供新的输出目录；这是待确认的用户可见变化。
- `examples/prepare_plugins.rs`：改为生成到显式指定的新交付根目录，而非直接覆盖已提交的示例包。普通 minimal/interaction/profiler 继续读取固定交付物，不因此现场构建插件。替换仓库内交付物由维护者显式执行，不暗删旧文件。
- README、API 注释、示例维护说明及所有调用者一起迁移，不保留危险的旧覆盖别名或兼容入口。

本次只解决单包生成与发布；`plugins.toml` 的更新仍是独立部署步骤，不据此宣称整个集合发布或运行实例切换已经原子化。

## 验收

- 新目标成功后，两文件完整，清单一致，现有包读取/安装路径可消费。
- 已有有效包、空目录、普通文件和末端符号链接被拒绝且不变，包含无关文件的目录也不受改动。
- 无效元数据、编码/大小错误不产生最终包；写入第二文件失败、发布失败时不暴露半包，不破坏其他旧包。
- 可控的发布目标冲突能安全失败；不靠磁盘写满或用户权限猜测构造不稳定回归。
- 临时清理失败、进程异常退出的残留有明确边界，不静默删除无关临时目录。
- 同一文件系统、本地 Linux/Windows 上分别验证目录发布与句柄关闭行为；未实际运行的平台不能宣称验收通过。
- CLI 和维护工具迁移后保持结果输出与错误退出约定；普通示例仍消费固定包。

不承诺断电持久性、跨文件系统或网络文件系统的统一原子性、已有目录原地热替换、并发目录编辑、自动回滚、自动索引切换或运行实例升级。这些不是本目标的隐含内容。

## 待确认的核心决策

是否接受停止原地覆盖，改成“新目录发布”，并同步调整当前默认输出到 `.` 的调用方式？推荐接受；如果必须保留原地覆盖，就不能同时承诺本方案的跨平台强保证，需要重新明确允许的失败和恢复语义，而不是偷偷退化成两个 rename。

确认该决策后，先落实 API/错误与测试契约，再实现、验证并写完成报告。本次只有方案研究与记录，没有修改运行代码或批准依赖变更。

## 调研依据

- [Rust std::fs::rename：同文件系统与目录替换限制](https://doc.rust-lang.org/std/fs/fn.rename.html)
- [tempfile TempDir：同目录暂存及清理边界](https://docs.rs/tempfile/3.27.0/tempfile/struct.TempDir.html)
- [tempfile Builder：目录位置和权限配置](https://docs.rs/tempfile/3.27.0/tempfile/struct.Builder.html)
- [tempfile 3.27.0 元数据、许可证与 MSRV](https://docs.rs/crate/tempfile/3.27.0/source/Cargo.toml)
- [atomicwrites：单文件原子写能力](https://docs.rs/atomicwrites/0.4.4/atomicwrites/)

## 成熟实现调研与修订建议

本节为 2026-11-17 用户要求查找最佳实践后的增补。前文保留原始提案；本节建议修订提交原语，不代表用户已批准停止覆盖、平台适配或依赖变更。

### 成熟项目实际上怎样做

| 项目 | 直接核对的实现 | 对本库的启发 |
| --- | --- | --- |
| uv | `Cache::persist` 先将完整临时目录移动到唯一 ID 的 archive store，再建立引用；Unix 引用用 symlink，Windows 用包含 ID/version 的普通文件；同 ID 竞争复用依赖 ID 唯一标识内容 | 包内容与“当前选择哪个包”分离，不试图普通 rename 覆盖非空目录 |
| Deployer | 新建编号 release，准备后用临时 symlink rename 替换 `current`；不支持原子路径时存在非原子降级 | 可以切换引用，但不能因此声称所有平台和所有读取过程都是整包快照 |
| rustup | `Transaction` 将旧文件/目录放入临时备份，失败时逆序回滚；源码写明 attempt，回滚失败记录 error | 备份回滚是另一种可接受的安装契约，不等于旧路径始终可用或回滚绝不会失败 |

源码依据：

- [uv cache：persist、persist_with_id、create_link、resolve_link](https://github.com/astral-sh/uv/blob/main/crates/uv-cache/src/lib.rs)。
- [uv fs：replace_symlink、write_atomic_sync、rename_with_retry](https://github.com/astral-sh/uv/blob/main/crates/uv-fs/src/lib.rs)。
- [uv 官方缓存并发与锁边界](https://docs.astral.sh/uv/concepts/cache/#cache-safety)。
- [Deployer 维护者说明](https://deployer.org/blog/atomic-symlinks)。
- [rustup Transaction 源码](https://github.com/rust-lang/rustup/blob/main/src/dist/component/transaction.rs)。

这些实现不能整套照搬：uv 的锁、唯一 ID 和受控缓存命名空间是其契约的一部分；其 Windows 引用首次创建还直接写入普通文件，不能据此推导所有路径都具备同一强保证。Deployer 文章把跨文件系统复制降级说成 rename 行为并不严谨：系统调用 rename 会报跨设备错误，复制降级属于 mv 等上层工具。本方案以系统 API 文档为准，不采用复制降级。

### 比原方案更强的提交原语

存在性预检可以保留为快速失败，但不负责正确性。建议最终提交使用系统级 no-replace：

- Linux：`renameat2(..., RENAME_NOREPLACE)`；目标已存在则失败，不存在“预检后被抢占再覆盖”的空目录竞争。
- Darwin：已有库使用 `renamex_np(..., RENAME_EXCL)`；rustix 的 `renameat_with` 也有 Apple 目标适配。
- Windows：候选封装使用 `MoveFileExW(..., 0)`，不设置 `REPLACE_EXISTING` 或 `COPY_ALLOWED`；微软文档支持移动完整同盘目录。不能仅凭包装库的“atomic”名称宣称 Windows 断电或所有文件系统的事务保证。
- OS/文件系统不支持所需原语时明确失败，不退回“检查后普通 rename”、逐文件覆盖或跨盘复制。

这能强化同目标发布竞争的保护，但不自动提供父目录被恶意替换时的沙箱，也不保证掉电持久性。

依据：[Linux rename/renameat2](https://man7.org/linux/man-pages/man2/rename.2.html)、[Rust rename](https://doc.rust-lang.org/std/fs/fn.rename.html)、[Windows MoveFileExW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)。

### Rust 复用候选与选择

- `tempfile`：仍推荐负责同父目录暂存与生命周期，不负责把目录提交到指定新名称；Drop 清理错误会被忽略，若要观察错误应显式 `close()`，异常退出仍可能残留。
- `renamore 0.3.2`：提供 `rename_exclusive`，有目录迁移测试，覆盖 Linux/Darwin/Windows，MIT OR Apache-2.0；严格入口不支持时失败。其 `rename_exclusive_fallback` 明确存在非原子降级，不采用。
- 不直接确定引入 renamore：最新发布为 2023-07-17，构建脚本使用 C 编译/链接探测并带 musl 分支；Windows 源码也明确承认是否原子更难判定。发布时间本身不证明有缺陷，但不足以据文档名称直接认定为最佳依赖。
- 当前更倾向 `tempfile` 加一个私有的严格发布适配：Linux/Apple 复用 rustix 的已有 rename API，Windows 使用官方 API 绑定。只封装系统调用、错误和路径转换，不复制 renamore 源码，不写随机命名器或通用文件系统事务框架。最终依赖和支持平台仍在方案阶段，新增依赖仅归 packaging。

依据：[renamore 文档及版本](https://docs.rs/crate/renamore/0.3.2)、[严格入口](https://docs.rs/renamore/0.3.2/renamore/fn.rename_exclusive.html)、[非原子 fallback](https://docs.rs/renamore/0.3.2/renamore/fn.rename_exclusive_fallback.html)、[构建脚本](https://docs.rs/crate/renamore/0.3.2/source/build.rs)、[目录测试](https://docs.rs/crate/renamore/0.3.2/source/src/tests.rs)、[Windows 源码](https://docs.rs/crate/renamore/0.3.2/source/src/windows.rs)、[rustix renameat_with](https://docs.rs/rustix/1.1.6/rustix/fs/fn.renameat_with.html)。

### 与本库的对应关系

建议仍然把本次范围限定为：校验完成 → 同父目录临时包 → 写完两文件并关闭句柄 → 严格 no-replace 发布新目录。已有目标不变，无需备份旧包或回滚旧包；停止覆盖的核心决策仍待确认。

不额外引入 `current` symlink 或另一套 store。`src/package/collection.rs:118-133` 已有包含 path、manifest、digest 的索引条目及不可变 PackageRef；`registry.rs:186-194` 会验证读取字节与索引摘要、嵌入清单一致。若以后需要切换集合，应优先复用既有 `plugins.toml` 做选择层，而不是平行建设入口。

这是设计推论，不是本次实现：集合更新需要单独定义索引发布、写者协调、读取快照及旧目录保留期。即使 symlink 替换本身不可分割，读取者多次解析 `current/...` 也可能跨越两代；必须固定一次解析出的版本或快照，不能只凭链接原子就声称任意多文件读取一致。

### 本次实际观察

一次性 Python/ctypes 脚本直接调用当前 Linux libc `renameat2`，在本地临时文件系统观察：

- 空目录、含旧内容目录、普通文件、有效 symlink、悬空 symlink，共 5 类已有目标，均返回 `EEXIST`；目标元数据与旧内容保持不变。
- 16 轮双写者同时发布，每轮恰好一方成功、一方 `EEXIST`；最终两文件均来自胜出方，失败方临时包仍在。
- 临时目录在脚本退出时清除，无仓库运行代码、依赖或固定交付物变更。

这只是当前 Linux 系统调用行为的调研证据，不是 Rust 封装验收，不是 Windows/macOS 验证，不是抗断电或所有文件系统证明。没有执行 Cargo 检查。
