# Rust 插件契约交付报告

日期：2026-11-07（延续同一任务记录）

状态：**Rust 声明 → 客户端与注入 → 产物元数据 → 生成清单 → 核装配与互调已贯通。两个 example 不再维护源 plugin.toml。** 当前限定既有同步字节协议，不宣称任意 Rust 类型编解码或 input/output 描述已经完成。

## 实现与归属

- 第一单元 `788d5d5ac34b`：依赖定义一次、能力归属命令引用；resolve 与缓存资源按真实当前调用逐次授权。固定 WIT、root FIFO、嵌套 Busy、取消和生命周期规则保持不变。
- `sdk/macros/`：SDK 所属过程宏。interface 保留真实 Rust trait，生成客户端及接口常量；plugin 一次收集 export 模块的 provide/require 类型别名，生成注入、分发和静态元数据。每组私有 trait 隔离同 state 的同名方法，不改写业务方法体。
- `sdk/src/__private.rs`：跨 crate 展开支持，仅做常量拼接与方法表核对；由 Rust 编译器求值外部接口常量，不让宏反射外部类型或依赖全局注册。
- `src/manifest/artifact.rs`：复用 wasmparser 提取唯一嵌入契约，沿用 Manifest 校验。缺失、重复、无效、超大报错，不执行插件，不替代代码/ABI 验证。
- `examples/componentize.rs`：复用现有编码入口，编码后复核嵌入元数据并生成旁车。plugin.wasm 对应 plugin.toml；没有源清单回退，拒绝组件/旁车同路径。输出不承诺两文件原子发布。
- `examples/plugins/contracts/` 与两个插件：共享 Rust 接口；使用普通依赖别名参数直接调用客户端。**删除 greeter/plugin.toml、uppercase/plugin.toml**。minimal 从组件提取清单，目录宿主使用打包生成物；文档与配置更新为生成的绑定名。
- `tests/authoring.rs`、`tests/library_examples.rs`：真实编译、提取、打包与互调验收。相关独立 fixture 锁文件同步新增依赖，没有修改其行为来绕过回归。

实现复用了已有 syn/quote、toml 和 wasmparser，不新增业务 codec、迷你 IDL、按业务能力特判或新的运行时所有者。

## 核心验收

- 无任何 example 源清单的情况下重新编译两个插件，自动打包后 minimal 输出 `HELLO`，目录 interaction 输出 `Hello, ADA!`；不是读取或复制旧模板。
- 跨 crate 客户端、同 state 多能力同名 run、多个注入客户端分别绑定不同实例，真实调用返回预期；组共享的依赖上界一致。
- **漏标 require 的客户端参数、遗漏接口方法均真实编译失败**，不是只检查宏展开字符串。
- release + fat-LTO 后静态段仍存在；core 与 component 提取结果相同；直接 cfg 的组、方法、依赖别名按当前配置生成；增量修改 Rust 后清单自动更新，不修改 TOML。
- 缺失元数据打包失败且不创建输出；重复、非法和超大元数据拒绝。带会 trap 的 start 函数也能只读提取，证明提取不执行插件。

## 验证

- `cargo test --workspace --locked -j2`：**169 通过，0 失败，1 项既有手动性能实验忽略**（含文档测试）。补充打包输出路径冲突断言后，library_examples 的 9 项再次全部通过。
- 根 workspace 全 targets clippy（`-D warnings`）、文档构建：通过。
- 独立 examples/plugins wasm32 workspace 构建及全 targets clippy（locked，warnings denied）：通过。
- 根、examples/plugins、tests/fixture 的 fmt check：通过；未改变既有 stable rustfmt 配置警告。
- rust-analyzer 检查新宏、展开支持、产物解析、作者验收及两个插件共 8 文件：0 诊断。
- 独立只读复核未见阻断问题；其发现的 runtime.toml 旧 alias 注释已修正。主代理复核全部差异后本地提交，不推送。

## 明确边界

- 自动收集的是类型声明的允许依赖上界，不是任意调用图分析。原始 SDK/隐藏展开桥有真实低层消费者，刻意绕过作者路径不享有静态声明完整性保证，核授权仍逐次执行。
- profile 仍为 `&[u8] -> Result<Vec<u8>, CallError>`；任意 Rust 业务参数、自动 codec 和 input/output 类型描述尚未实现。不支持的签名、条件属性重写等明确报错，不暗中选协议。
- 生成客户端不能证明业务协议语义兼容；目录登记仍读取最终清单，不校验事后人为篡改的旁车与嵌入段一致。构建工具复核输出一致，但不承诺原子发布、签名或防篡改。
