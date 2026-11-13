# 主要类型各自是什么

下面按「它在现实里对应什么」来认。不是字段手册。字段和错误变体看 `cargo doc`。名字容易混的，先看[这些名字别混](names.md)。

## 一张对照

| 类型 | 它是什么 | 它不是什么 |
| --- | --- | --- |
| `Kernel` | 这台宿主。制品、实例、队列、引擎都在它手里 | 你的业务对象，也不是配置文件 |
| `Limits` | 这台宿主实际执行时用的上限 | 配置文件里的请求，也不是「允不允许改参数」 |
| `LimitOverrides` | 配置里写出来的那几项参数请求 | 还没生效的限额。省略的项用入口的默认 |
| `LimitAllowance` | 可选。只检查「配置里明确写了的参数」能不能要 | 全局硬上限。不填它，不等于执行没有限制 |
| `BehaviorPolicy` | 程序允许这台宿主做哪些事 | 运行配置。toml 改不了它 |
| `RuntimeConfig` | 这次运行的选择：读哪些包、哪些候选、哪些根、要不要改几项限额 | 授权，也不是已经启动的结果 |
| `RuntimeInstance` | 配置里的一个候选：实例名、对应哪个包、依赖想绑谁 | 启动指令。没被选中就不会起来 |
| `KernelBuilder` | 一次性准备台。读配置、登记、提交启动，然后把 Kernel 交出来 | 长期持有的第二套运行时 |
| `Manifest` | 插件声明：我是谁，提供什么，依赖什么 | 正在运行的实例 |
| `PackageId` | 插件身份：id 加精确版本 | 目录名、实例名、能力名 |
| `PackageInfo` | 一次目录登记留下的快照：当时的路径、声明、制品编号 | 活的文件绑定。改磁盘不会更新它 |
| `ArtifactId` | 这台 Kernel 里一份已编译组件的编号 | 插件身份。同一身份用 `install` 可以有多份制品 |
| `InstanceSpec` | 一次启动意图：用哪个制品，实例叫什么，依赖绑到谁 | 已经创建的实例 |
| `BindingTarget` | 绑定指向这次新实例的名字，或一个已有实例的编号 | 能力名。它指的是实例，不是业务协议 |
| `AssemblyRequest` | 这次的允许名单，加上要启用的根 | 「把装过的全启动」 |
| `AssemblyPlan` | 选好的方案：谁新启动、复用谁、按什么顺序初始化 | 资源预约。交给 `activate` 时还会再检查 |
| `ProviderCandidate` | 歧义报错里的一个选项 | 又一份注册记录 |
| `InstanceId` | 某一个实例这一代的编号 | 可复用的实例名 |
| `Phase` | 实例现在走到哪一步 | 调用有没有在飞。那个看快照里的 `in_flight` |
| `InstanceSnapshot` | 某一刻的实例状态副本 | 改它不会改内核 |
| `Operation` | 你拿来等结果、或在排队时取消的回执 | 工作本身。丢掉它不会取消已入队的工作 |
| `CapabilityHandle` | 宿主调用某个正在跑的实例的某项能力 | 可以传给另一台宿主的身份 |
| `EnabledPlugins` | 这一批新起来的实例，以及实际复用了谁 | 停止令。丢掉回执不会停止 |
| `StopReport` | 逐个停止的结果。可能一部分成功、一部分失败 | 「全部停好了」的保证 |
| `Profiler` | 可选的过程记录和快照 | 第二套运行状态。失败后也还能查已有记录 |

作者侧的 `Plugin`、`Client` 不在宿主包里。它们在 `kernel-sdk`，见[插件作者这边](authoring.md)。

## 运行时

`Kernel` 是你要长期拿着的那个值。创建时限额就固定了。以后配置里如果要求另一套限额，已有的 Kernel 会拒绝，让你新建一台。它不会在跑着的时候改全局上限。

`Kernel::new` 是低层入口。它假定你自己控制每一次安装和启动，所以行为策略是放开的。不要把这个入口交给一段你不信任的代码，指望配置文件替你守门。要守门，用 `Kernel::with_policy` 或 `Kernel::builder`。那两条默认拒绝读配置、加载目录、额外拉起依赖、复用已有实例。

`Phase` 五步，外面真正能调用的只有 `Running`：

| 阶段 | 意思 |
| --- | --- |
| `Initializing` | 正在创建这个组件实例，`init` 还没完成 |
| `Ready` | 这个实例的 `init` 成功了，但这一批还没一起发布。同批依赖可以用它，外面还不行 |
| `Running` | 整批成功，外面可以拿句柄调用 |
| `Stopping` | 正在停。排队还没开始的调用会被拒绝 |
| `Ended` | 结束了。历史里可能还留着诊断 |

`Termination` 只有在结束后才有：正常停完是 `Clean`，中途出错是 `Faulted`。

## 声明

`Manifest` 是一份数据，不是一个正在跑的对象。里面四块：

- `id` 和 `version`：插件身份。版本必须精确相等才算同一个。
- `provides`：能力名对应一项 `ProvidedCapability`。里面是这个能力的版本，以及命令表。
- 命令上的 `CommandDecl`：这个方法允许使用哪些依赖别名。空的就是不允许用任何依赖。
- `dependencies`：别名对应一个 `Dependency`，写明要的能力 id、精确版本、是否可选。

`InstanceSpec` 是「准备启动一个叫这个名字的实例」。`bind` 把某个别名指到 `BindingTarget::Batch("某个本次新实例名")` 或 `BindingTarget::Existing(某个已有编号)`。不写绑定，必需依赖才参加自动选择；可选依赖就保持缺席。

## 装配和回执

`AssemblyRequest` 先写根的实例名，再放入允许启动的 `InstanceSpec`，以及允许复用的 `InstanceId`。根必须出现在允许启动的名单里。这张名单不是「所有已安装制品」。

`assemble` 返回 `AssemblyPlan`。你可以先看 `starts`、`reused`、`initialization_order`，再决定要不要执行。走这条计划时，`starts` 的顺序是你 `allow_start` 放进去的顺序，`activate` 返回的编号也是这个顺序。`initialization_order` 才是依赖先启动的顺序。停的时候要用初始化的反序，所以消费计划前把清理顺序留下。计划被 `into_specs` 消费掉以后，这份顺序就不在计划里了。

`EnabledPlugins` 是配置驱动或批量启用之后的回执。用实例名查这一批的编号。`stop_batch` 按这一批的反序停。它不停复用的旧提供者，也不去停外面还有的消费者。

`Operation` 上的 `wait` 要和驱动配在一起。`cancel` 只对还排着队、还没开始执行的工作有效。已经开始的会继续，直到它自己的执行预算用完。

## 包

`PackageId` 就是声明里的 id 加版本，用来在配置里点名，也用来查询目录登记。`PackageInfo` 是登记之后的只读描述。`packages()` 按身份排序列出它们。查到包，不表示实例已经起来。

`read_package_manifest` 只读 `plugin.toml`，不编译、不执行，也不证明这份包一定能加载。`register` 则会读组件并编译。

`PluginPackager` 在 `packaging` feature 后面。它把 core wasm 包成目录，不创建 Kernel，也不跑插件。只使用包的程序不必打开这个 feature。

## 错误大致分三摊

不要去解析错误文本。看类型。

- `Error`：这台 Kernel 上的运行失败。限额不合法、声明不合法、实例不对、队列满、业务拒绝、插件 trap，都在这里。
- `ManagementError`：读配置、读目录、登记包时的失败。文件没有、语法不对、行为被拒绝、批量加载有失败项。
- `AssemblyError`：这次计划选不出来。没有根、根不在允许名单里、缺提供者、提供者歧义、绑定指向了不允许的目标。

`Error::Application` 是插件自己拒绝的业务失败，字节原样回来。`Error::Fault` 是插件崩了或执行预算用尽。崩了之后这个实例不会再被调用。`BehaviorDenied` 是程序没授权，和参数写错、文件读失败不是一类。
