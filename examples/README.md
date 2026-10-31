# 库使用示例

这里的示例是库的消费者，不是测试夹具。两个插件分别编译为独立 Wasm 组件，宿主只使用 `kernel` 公共 API，插件只使用 `kernel-sdk`。

## 从零构建并运行

在**仓库根目录**依次执行。需要 Rust 1.97 或更新版本；首次构建需要下载锁定依赖。内存受限时保持最多两个并行编译任务。

### 1. 独立编译插件

```sh
rustup target add wasm32-unknown-unknown
cargo build --manifest-path examples/plugins/Cargo.toml --target wasm32-unknown-unknown --target-dir examples/plugins/target --locked -j2
```

`examples/plugins/` 有自己的 workspace 和 `Cargo.lock`，不参与宿主的默认目标构建。它包含两个不同的 `cdylib`，不是同一测试夹具的 feature 变体。

### 2. 包装为组件

```sh
cargo run --locked -j2 --example componentize -- examples/plugins/target/wasm32-unknown-unknown/debug/example_uppercase.wasm target/example-plugins/uppercase.component.wasm
cargo run --locked -j2 --example componentize -- examples/plugins/target/wasm32-unknown-unknown/debug/example_greeter.wasm target/example-plugins/greeter.component.wasm
```

SDK 编译得到的是带 WIT 元数据的 **core module**，还不能直接传给 `Kernel::install`。`componentize` 复用现有 `wit-component::ComponentEncoder` 校验并编码，不需要另装 `cargo-component`、`wasm-tools` 或 WASI adapter。

输出目录会自动创建，同名输出文件会被覆盖。这个入口用于可信的本地构建产物，不是带输入配额、签名或归档处理的生产分发工具。

### 3. 最小宿主

```sh
cargo run --locked -j2 --example minimal
```

stdout：

```text
HELLO
```

阅读 [`minimal.rs`](minimal.rs)：磁盘清单与组件 → `install` → `activate` → 应用驱动 → `submit` → 再次驱动 → `stop`。`Operation::wait` 不会自行推进工作。调用结果先保存，显式尝试停止后才传播错误；Drop 不是正常关闭。

### 4. 插件互调

```sh
cargo run --locked -j2 --example interaction
```

stdout：

```text
Hello, ADA!
```

阅读 [`interaction.rs`](interaction.rs) 和两个插件源码：

```text
宿主 submit(example:greeter, greet, "Ada")
  → greeter: Client::resolve("uppercase")
  → uppercase: convert("Ada") → "ADA"
  → greeter: 拼接 "Hello, ADA!"
  → 宿主收到响应
```

greeter 在清单中声明必需依赖；宿主通过 `AssemblyRequest` 给出启用根和允许启动的候选，不再手写 `BindingTarget::Batch("uppercase")`。`Kernel::assemble` 依据能力名与精确版本选出唯一提供者，生成绑定和启动计划，再交给已有 `activate`。

候选仍故意把消费者列在前面；`starts()` 和返回 ID 保持候选插入顺序，初始化按计划的依赖顺序进行。示例从计划保存名称映射及逆初始化清理顺序，只停止本次新实例；调用失败也尝试显式停止，不依赖自动级联。

这里的两个本地候选由示例宿主明确授权，不代表安装任意插件后都会自动获得服务入口。实际应用可从运行时输入建立相同请求；多个合格提供者会报歧义，需显式选择，装配器不按文件名或安装顺序猜测。

两个宿主默认读取仓库的 `target/example-plugins/`。也可以把组件放在其他目录：

```sh
cargo run --locked -j2 --example minimal -- /path/to/components
cargo run --locked -j2 --example interaction -- /path/to/components
```

目录内仍使用 `uppercase.component.wasm`／`greeter.component.wasm` 这两个名字；业务清单始终从仓库内对应插件目录读取，不编译进宿主。

## 插件作者入口与业务约定

- [`plugins/uppercase/src/lib.rs`](plugins/uppercase/src/lib.rs)：实现 `Plugin`，用 `register_plugin!` 导出；SDK 提供默认 init／stop，本例没有需要额外管理的资源。
- [`plugins/greeter/src/lib.rs`](plugins/greeter/src/lib.rs)：用 `Client` 调用已声明的依赖，不自行实现大小写转换。
- [`plugins/uppercase/plugin.toml`](plugins/uppercase/plugin.toml)、[`plugins/greeter/plugin.toml`](plugins/greeter/plugin.toml)：能力名、精确版本和依赖声明。包版本是示例 crate 的版本，不替代业务能力版本。

| 能力 @ 版本 | 方法 | 输入 | 输出 |
| --- | --- | --- | --- |
| `example:uppercase@1.0.0` | `convert` | UTF-8 字节 | Unicode 大写后的 UTF-8 字节，例如 `Straße` → `STRASSE` |
| `example:greeter@1.0.0` | `greet` | UTF-8 字节 | 委托 uppercase 后拼接 `Hello, …!` |

非法 UTF-8 和不支持的方法返回业务错误，不用 panic 表达。业务字节协议由这些示例自己约定，不加入内核或固定 WIT。安装时检查 ABI 和清单，不代表宿主能证明任意业务实现遵守语义。

这些示例使用本地可信插件，stdout 展示原始业务文本。接入不可信插件时仍需遵守根 README 的终端输出、资源配额和软截止时间边界。

## 检查

```sh
cargo test --locked -j2 --test library_examples
cargo clippy --workspace --all-targets --locked -j2 -- -D warnings
cargo fmt --all --check
cargo fmt --manifest-path examples/plugins/Cargo.toml --all --check
```

宿主和 guest 使用不同编译目标，因此根 workspace 的 fmt／clippy 不自动检查独立 guest workspace。单独检查 guest：

```sh
cargo clippy --manifest-path examples/plugins/Cargo.toml --target wasm32-unknown-unknown --target-dir examples/plugins/target --workspace --all-targets --locked -j2 -- -D warnings
```
