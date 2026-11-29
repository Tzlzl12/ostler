# 宿主提供包声明

宿主可将自己的部署记录转换为 `PackageRef::from_declaration(directory, manifest, expected_sha256)`，再通过 `InstanceCandidate::new` 参加装配。[构造入口](../crates/ostler/src/package/collection.rs#L169)校验内存清单并固定目录；摘要是整个组件的预期 SHA-256。索引适配器负责解码十六进制摘要、解析相对路径和排除重复条目，之后使用同一构造入口。[加载入口](../crates/ostler/src/package/registry.rs#L181)继续负责目录授权、按需校验及复用已经核验的制品。

建议裁判覆盖直接声明的公开入口。在目录尚未创建时，合法声明应构造成功，无效清单应返回元数据错误。随后仅放置与清单、摘要相符的 `plugin.wasm`，允许该目录的宿主应能准备激活。分别换用错误摘要、有差异的合法清单、未授权的目录，在独立 Kernel 中验证对应失败。

若后续提供 CLI `build-index`，以输出文件的父目录作为包路径的基准。跨平台嵌套路径的序列化及历史反斜杠文件名兼容性属于索引格式议题，需单独确定验收输入。
