# 独立打包示例实现报告

日期：2026-11-17。
状态：已实现并在 Linux 实际运行通过。
讨论：[范围与示例规则](../discussions/2026-11-17-packaging-example.md)。
源码：[examples/packaging.rs](../../../examples/packaging.rs)。

## 内容与边界

- 新增独立 packaging 示例，源码直接展开限制配置、发布、读取 PackagedPlugin 结果、匹配 TargetExists 四步；不把库调用藏入辅助层。
- 首次发布失败或第二次非预期错误返回失败；示例内部预期重复发布处理后成功退出，外部用同一路径重跑则正常失败。
- 阶段和转义后的身份/路径写 stderr，全部演示成功后 stdout 输出转义后带引号的目录；交付物由调用者保留，不自动删除或续写。
- Cargo.toml 仅登记 packaging required-features；不改公共库接口、CLI、运行机制或依赖。
- examples/README.md 提供真实 uppercase core 的显式构建、运行和中间产物清理命令，区分 component 与 core；根 README 登记独立阅读入口。
- 固化后续规则：独立使用场景的新能力/重要契约优先新增聚焦 example，同场景扩展更新原示例，内部优化/普通修复不机械增文件。

## 实际验证

经 scripts/cargo-safe 执行：

1. `build --offline --locked --release --manifest-path examples/plugins/Cargo.toml -p example-uppercase --target wasm32-unknown-unknown --target-dir target/packaging-example-guests`：成功，使用仓库真实 SDK 插件，不构造 metadata-only 替身。
2. `build --offline --locked --features packaging --example packaging`：成功。
3. 一次性 Python 脚本实际启动新示例：
   - 首次发布生成完整两文件，身份 example-uppercase@0.1.0，声明含 example:uppercase；内部第二次发布处理 TargetExists，退出 0。
   - 观察 stderr 四阶段，stdout 为转义后带引号的最终目录。
   - 外部重复运行退出 1，stdout 为空，已有两文件逐字节不变。
   - 缺零/一个参数、多余参数均退出 1，无输出目录或成功 stdout。
   - 无效 core、误用已生成 component 作为 core 均退出 1，不创建输出父目录，不更改已发布包。
   - 无暂存包残留；脚本临时输入和交付物全部自动清除。
4. `clean --manifest-path examples/plugins/Cargo.toml --target-dir target/packaging-example-guests`：成功，清除独立 guest 编译中间产物。

对新增 Rust 文件执行 rustfmt；全局 formatter 配置的 nightly-only/旧选项产生既有配置警告，未修改全局配置。未运行全仓测试，没有新增永久测试；本次为调用现有 API 的教学示例，以真实运行场景证明行为。

## 遗留与交付

未新增平台适配，macOS / Windows 未实测，沿用库原有平台限制；成功打包不等于 ABI 验收或插件启动。原固定 examples/packages 不变，用户已有文档界面改动不混入本次提交。

本地交付 change：`skwznsnkoxlp`。只本地提交，不推送。

交付文档校验：两个记录的 4 个本地链接，以及新示例源码入口和 README 导航标题有效。
