# 独立打包示例

日期：2026-11-17。
状态：用户以“开始”批准实施。
报告：[实现与验证](../reports/2026-11-17-packaging-example-report.md)。
相关能力：[新目录安全发布](2026-11-17-package-publication-consistency.md)。

## 背景与结论

用户通过新增 example 最快理解公开 API，要求后续能力有足够独立使用场景时提供聚焦的可运行示例。本次已有 prepare_plugins 只负责固定两个插件的维护生成，不代替单包教学入口。

新增 examples/packaging.rs，直接展开四步：配置 PluginPackager 输出大小预算，消费真实 core Wasm 发布到指定新目录，通过 PackagedPlugin.directory/manifest 查看结果，再次发布到同一目录并匹配 PackagingError::TargetExists。首次发布失败和非预期错误正常向外返回，不当成教学成功；已发布目录由调用者保留，不自动删除或覆盖。

## 边界

- 使用现有公共 API，不改库行为、CLI 或固定示例包，不新增依赖。
- 输入 core 和新输出目录必须显式提供；不隐式运行 Cargo，不伪造 metadata-only core，不把组件当作 core。
- Cargo 示例要求 packaging feature，普通宿主示例仍无需该 feature 或重建 guest。
- 阶段与身份信息写 stderr；成功完成后 stdout 输出转义后的包目录，避免未成功却输出最终结果。
- 不加入 Kernel、集合索引、部署管理、权限策略或运行时调用，保持一个主题。

## 示例维护规则

有独立使用场景的新公开能力或重要行为契约，优先提供独立可运行 example；同一场景增加一步就更新现有 example；纯内部优化或普通修复不机械新增文件。示例优先展示公开 API 调用顺序、输入、结果、典型错误和清理责任，不将主流程藏入辅助层，不要求先读测试或报告。

## 修改与验证计划

新增 examples/packaging.rs；Cargo.toml 登记 required-features；examples/README.md 提供真实 uppercase core 构建、运行、预期冲突和交付物保留说明；根 README 登记阅读入口。

使用 scripts/cargo-safe 显式编译已有 uppercase guest 与新示例，再实际运行首次发布/内部重复发布、外部重复运行、参数错误和无效输入；验证已有包内容不变及输出身份。验证脚本临时交付物用完清除，独立 guest 编译中间产物通过 cargo-safe clean 清理。只做本次本地提交，不推送，保留用户已有文档界面修改。

## 落地

已新增独立示例并登记 feature 与文档入口，真实 uppercase core 的成功发布、预期冲突和异常输入场景在 Linux 通过。临时交付物与独立 guest 中间产物已清理；具体命令与观察见实现报告。后续公开能力的示例规则已写入 examples/README.md，不仅保留在聊天中。
