# 一次启动怎么走

先看低层的一条路。它和 `examples/minimal.rs` 是同一条。配置驱动的写法只是把前面几步收进准备台，后面仍然要你驱动。

## 插件还没进宿主之前

1. 作者用 SDK 写 trait，编译成 `wasm32-unknown-unknown` 的 core module。这一步还不能安装。宿主要的是组件，不是这份 core module。
2. 打包工具把它包成一个目录：`plugin.toml` 和 `plugin.wasm`。打包会检查嵌进去的声明和包出来的声明一致。失败时目录还没写。打包不执行插件，也不调用 Cargo。

到这里，宿主还不知道有这个插件。

## 低层：你自己拿着字节

以大写插件为例。调用 `convert`，送入 `hello`，得到 `HELLO`。

1. `Kernel::new(Limits::default())` 创建宿主。引擎建好了，还没有任何制品。这个入口的行为策略是放开的。
2. 从包目录读 `plugin.wasm`，用 `Manifest::from_wasm` 抽出声明。声明来自组件里嵌的元数据，不是你再手写一份。
3. `install(清单, 字节)` 检查声明、ABI、导入，并编译。返回 `ArtifactId`。插件还没执行。没有实例，没有 `init`。
4. `activate` 放进一个 `InstanceSpec::new("uppercase", 制品编号)`。这一步只入队，返回 `Operation`。还是没有跑。
5. `drive().await` 才创建实例、调用 `init`。然后 `wait` 拿到 `InstanceId`。
6. `capability(编号, "example:uppercase")` 拿句柄。`submit(句柄, "convert", b"hello")` 再入队。再 `drive`，再 `wait`，才拿到响应字节。
7. `stop(编号)` 入队，再 `drive`，再 `wait`。停也是工作，不是函数返回时就已经停完。

中间任何一次，如果你只 `wait`、不 `drive`，就会停在那里。库不会在背后帮你推。

```text
编译 core wasm
    → 打包成目录（不执行）
    → Kernel::new
    → install（编译，不执行）
    → activate 入队
    → drive（这时才 init）
    → submit 入队
    → drive（这时才 call）
    → stop 入队
    → drive（这时才 stop）
```

## 有依赖时，多一步计划

问候插件要调用大写插件。你不能只启动问候。

低层写法是你自己把两个 `InstanceSpec` 放进同一次 `activate`，并用 `bind` 把问候的依赖别名指到大写实例的名字。宿主会按依赖先初始化。整批都 `init` 成功，才一起变成 `Running`。有一个失败，只收拾这一批新创建的，不会去动以前已经在跑的实例。

你也可以先 `assemble`。根写问候实例的名字，两个规格都 `allow_start`。唯一能提供那个精确能力的候选会被选中。有两个都提供，计划失败，让你显式绑定。计划看完觉得对，再 `activate(plan.into_specs())`。

`assemble` 期间没有实例被创建，名字也还没被占上。你后来又 `install` 了一个也能提供同样能力的插件，已经生成的计划不会因此改选。执行前仍会再看实时状态。提供者已经停了、名字被占了、额度不够，启动仍然失败。计划不是一张保证成功的预约单。

## 配置驱动：同一条路，准备台多做几步

`examples/interaction.rs` 走的是这条。源码里不写插件名单。

1. 程序构造 `BehaviorPolicy`：允许读配置、加载目录、为根拉起依赖。这一步是授权，toml 里写不了。
2. `Kernel::builder().policy(...).config_file("runtime.toml").prepare()`。这里同步读文件、登记包、编译、做出计划、把启动入队。返回 Kernel 和启动用的 `Operation`。guest 仍然没执行。
3. `drive`，再 `wait`，得到 `EnabledPlugins`。
4. 用回执里的实例名找到这一批的编号，再 `capability` / `submit` / `drive`。
5. 用完调用 `stop_batch`。它在你等待的时候会驱动 Kernel，也会把别的已入队工作一起推一把。按这一批初始化的反序停。复用的旧提供者不在这份回执的停止范围内。

`runtime.toml` 里 `packages` 是去哪读。`instances` 才是这次允许启动的候选。`roots` 是要启用的根。没被根或依赖选中的候选不会启动。

配置可以只有 `packages`、没有根。那时准备台只登记，启动回执是空的。这和「读了配置就会把插件跑起来」不是一回事。

## 两条路在哪里汇合

不管你手写规格，还是从 toml 转成 `AssemblyRequest`，后面都是同一套：

依赖按能力名和精确版本检查，初始化依赖先行，失败只收这一批，停止不级联，调用都要入队再驱动。

配置文件不是另一套生命周期。它是可选的输入适配。你的程序可以从界面、数据库或自己的配置系统直接构造 `AssemblyRequest`，完全不碰这个 toml。
