# 003 包发布一致性

日期：2026-11-17。
状态：实现与调用迁移已交付，Linux 针对性回归及实际场景通过；macOS / Windows 未实测，跨平台运行验收未完成。
来源：[本聊天十五项原始清单第 6 项](../../omp/discussions/2026-11-17-library-improvement-list.md)。
方案：[库层包发布一致性](../../omp/discussions/2026-11-17-package-publication-consistency.md)。
阶段报告：[实现与验证结果](../../omp/reports/2026-11-17-package-publication-consistency-report.md)。

## 目标

打包失败不破坏原有可用包，避免两个文件分别覆盖形成半更新。职责属于库的 PluginPackager；CLI 仅同步受影响的既有调用，不新增功能。

## 已确认契约

- 用户已以“可以，开始实现”批准新目录发布及取消旧覆盖行为。
- 完整写入同父目录临时包，通过严格 no-replace 发布；预检只用于早失败。采用 tempfile、rustix / Windows API 绑定的私有薄适配，不做非原子降级。
- CLI 显式必填 --out-dir；维护工具原子占用新交付根目录并独占创建索引，失败后不自动续写。
- 整包改名成功后只解除清理责任；失败清理保留主错误和残留位置。不加入热更新、集合切换、部署管理或后台清理。

## 验证与交付

22 个包模块测试、5 个打包集成测试、4 个 CLI 测试通过；真实 guest 调用、维护工具完整/部分生成、已有根拒绝及 Unix umask 场景通过，默认 feature 库检查通过。具体命令、初次编译修正及平台限制见报告。

本地交付 change 为 `zopmzuvn`，不推送。macOS / Windows 分支与测试已实现，但当前无对应运行环境，未编译或实测；Windows symlink 回归需具备权限后显式运行。不以本次 Linux 结果宣称跨平台全部验收。

返回[待办索引](index.md)。
