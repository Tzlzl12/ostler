# Rust 插件契约交付报告

本次更新：按用户确认的作者 API 简化方案完成迁移；沿用原任务记录。

## 当前作者入口

- `#[kernel_sdk::plugin]` 默认使用调用方 Cargo package.name/package.version；id、version 可独立覆盖。生成代码中的 env! 由调用方编译求值，不扫描文件，不取宏 crate 的环境。
- `#[provider]` 标记唯一的真实结构体；`#[require]` 标记客户端字段。普通字段按各自 Default 初始化，provider 与客户端本身不要求 Default。字段名就是绑定名。
- 平铺的 `#[export] impl Greeting for Greeter` 是真实 Rust trait 实现。Rust 负责签名与完整性检查，多 trait 的同名方法以 UFCS 分发；移除 state 参数、嵌套 export 模块、provide/require 别名组及私有命令 trait。
- 用户明确选择统一权限：全部导出命令引用 provider 的全部依赖字段。不是方法调用图分析；核仍逐次校验实际当前命令、绑定和撤销。
- interface 的能力 id/协议版本仍独立声明；生成 Client 是远程调用代理，也实现该接口 trait，不携带提供者业务对象。

## 涉及文件与边界

- `sdk/macros/src/{lib,interface,plugin}.rs`：新语法解析、真实 trait 导出、字段构造、Cargo 默认值、同源清单生成。保留接口声明和方法体，不猜测 Client 路径。
- `sdk/src/__private.rs`：隐藏的 Contract 编译期描述；interface 为 dyn Trait 提供常量，Client 转发同一描述。这里只利用类型系统解析跨 crate/re-export/重命名路径，不创建运行时 trait 对象。删除不再需要的手工方法集合检查与 METHODS 表。
- 生成的私有低层适配器仅保存 Option<Provider>：Default 为空，init 注入客户端并构造 provider，call 直接 UFCS；stop 继续由既有 register_plugin 清理与 Drop。没有为 Client 伪造 Default，没有修改核、WIT、调度、取消或宿主策略。
- export 的目标类型由 Rust 验证与 provider 等同，支持 self:: 路径及类型别名；不能把另一个结构体的实现误当作 provider 导出。
- `examples/plugins/{contracts,greeter,uppercase}/src/lib.rs`：两个真实例子与共享接口迁移，接收者签名按真实 trait 对齐。包身份现在是 `example-greeter@0.1.0`、`example-uppercase@0.1.0`，协议仍是原有 `1.0.0`。源 plugin.toml 继续不存在。
- `examples/runtime.toml`、两份 README、`tests/{authoring,library_examples}.rs`：配置、用法及验收同步迁移。产物提取与打包入口沿用前次已验证实现，无手写清单回退。

## 验证结果

- 全 workspace：**169 通过，0 失败，1 项既有手动性能实验忽略**。
- 真编译与运行验证：非 Default provider、普通字段默认值、多能力同名 run 共享状态、多个字段绑定不同提供者、不同能力客户端、跨 crate 与重命名 trait、self:: 路径及类型别名。
- 编译失败验证：漏 require 的客户端字段、trait 缺失方法、缺 provider、旧 state 参数、错误结构体的导出（即使真实 provider 另有该 trait 的未导出实现）。
- cfg 同步验证覆盖 impl、方法、依赖及普通字段，包括关闭的同名方法；raw 方法名在客户端和远端分发中一致。
- release/fat-LTO 元数据保留、组件编码前后一致；增量新增字段自动更新全部命令引用；只改 Cargo 版本也自动更新生成清单；id/version 单项覆盖不影响另一默认值或协议版本。
- 两例实际重新构建、自动打包、运行：minimal 输出 `HELLO`；interaction 输出 `Hello, ADA!`。
- 根与独立 Wasm workspace 的全 targets clippy（warnings denied）、文档构建、三 workspace 格式检查通过。rust-analyzer 检查 8 个相关文件：0 诊断。
- 当前 Neovim 原先持有未修改但未重读的旧源缓冲区及失效宏服务；仅刷新未修改缓冲区、重启该 Rust workspace，并清除已停止客户端的残留诊断。新代码在当前编辑器实际展开 greeter/uppercase 宏均成功，诊断为零；未改变编辑器配置或覆盖未保存内容。
- 独立只读复核未见阻断或需要结构扭曲的问题。主代理复核后本地提交，不推送。

## 边界与遗留

仍保持同步字节 profile：`&[u8] -> Result<Vec<u8>, CallError>`；任意业务 codec、自动 input/output 描述未实现。provider 的条件变体应将 cfg 放到整个 plugin 模块，复杂条件属性与泛型不支持。自定义构造/生命周期钩子本次未新增。

自动声明保证适用于作者路径，不覆盖故意绕过隐藏桥或原始 SDK 的代码；业务语义兼容、生成目录的防篡改及两文件原子发布仍不作承诺。同一能力 id 的重复导出、非法 manifest 名称由打包提取校验拒绝。

## 聚焦 API 复核清单

| 项 | 位置与契约 | 结论 |
| --- | --- | --- |
| I1 | interface::expand：协议声明生成真实 trait、Client 和单一描述；无文件副作用，非法声明报编译错误 | 保留；跨 crate/重命名及 raw 方法实测 |
| P1 | plugin 的选项与 identity_parts：独立显式覆盖优先，否则调用方 env!；不从包名推导能力 | 修订完成；Cargo 版本变更与单项覆盖实测 |
| P2 | take_provider / generate 构造段：唯一 provider，字段决定依赖；init 完成后才写 Some，resolve 的普通错误不提交半成品 provider | 修订完成；无 Default 客户端或额外运行时；普通失败仍由既有桥与核回滚清理 |
| P3 | take_export / provider_checks / dispatch：真实 impl，目标类型等同 provider，UFCS 保留同名方法；cfg 同步进清单 | 修订完成；正常别名与错误目标均真编译验证 |
| L1 | 既有 register_plugin：Default 适配器→init→call→stop/drop；init 失败不得继续 call，核负责既有回滚 | 保留；stop 资源释放与全量生命周期回归通过，未新增用户 hook |

跨操作追踪：Cargo 元数据→包身份→包登记；interface→类型描述→能力协议匹配；依赖字段→清单键和 init resolve 同一别名→租约→当前命令授权；trait impl→能力/方法分发及命令引用。旧入口已移除，低层消费者仍走原 SDK。复核限于本次作者接口与这些接缝，不宣称重新全面审计未修改的 Kernel。
