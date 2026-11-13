# 插件作者这边

作者不写宿主，也不手写 `plugin.toml`。作者写 Rust trait。宏负责分发、生成客户端、把声明嵌进 wasm。

## 一项能力是一个 trait

共享的协议放在双方都依赖的 crate 里，不要放进宿主。仓库示例里，`example:uppercase` 是这样一个 trait：一个方法 `convert`，进字节，出字节，失败用 `CallError`。

```rust,ignore
#[kernel_sdk::interface(id = "example:uppercase", version = "1.0.0")]
pub trait Uppercase {
    fn convert(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError>;
}
```

`id` 和 `version` 是这项能力的身份，不是 crate 名。版本要精确。你改了字节格式却不改版本，对方仍然会按旧约定来调。宿主不会帮你发现这件事。

## 一个插件是一个模块

```rust,ignore
#[kernel_sdk::plugin]
mod plugin {
    #[provider]
    struct UppercaseProvider;

    #[export]
    impl Uppercase for UppercaseProvider {
        fn convert(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            // 字节格式由这个 trait 的双方约定。宿主不看。
        }
    }
}
```

不写 `id` 和 `version` 时，插件身份用编译时的包名和包版本，也就是 `Cargo.toml` 里的 `name` 和 `version`。示例里大写插件因此是 `example-uppercase` `0.1.0`。要改身份，写在 `#[plugin(id = "...", version = "...")]` 上，不要依赖目录名。

需要别的能力时，在提供者结构体里声明客户端。字段既是清单里的依赖，也是能调用的 Rust 客户端。宏会生成 `UppercaseClient` 这种名字。

```rust,ignore
#[provider]
struct Greeter {
    #[require]
    uppercase: UppercaseClient,
}
```

`greet` 里写 `self.uppercase.convert(payload)?`，看起来像普通方法调用。穿过边界时，它仍然是别名、方法名和字节。对方没绑上，或者这个方法的声明不允许用这个依赖，会在宿主侧失败。

`init` 和 `stop` 有默认空实现。要做准备或清理，在插件类型上实现。宿主只会在你显式停止时调用 `stop`。调用方把等待用的回执丢了，不会触发它。

## 编译和打包是两步

插件 crate 的类型是 `cdylib`，目标是 `wasm32-unknown-unknown`。产物是 core module。SDK 把 WIT 和声明嵌在这里。它还不能直接 `install`。

第二步用带 `packaging` feature 的宿主库，或命令行的 `kernel package`，把它包成组件目录。输出目录里固定是 `plugin.toml` 和 `plugin.wasm`，不能改文件名。校验失败时目录还没写。写入过程中如果 IO 失败，可能留下半份目录。登记和分发要等打包成功之后。

插件作者不必依赖 Kernel，也不必依赖命令行工具。打包是使用这些插件的应用，或者构建脚本的事。
