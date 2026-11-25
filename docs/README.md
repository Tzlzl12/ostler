# 文档

用 mdbook 管理。章节在 `src/`，目录在 `src/SUMMARY.md`。

在仓库根目录：

```sh
mdbook serve docs
mdbook build docs
```

`serve` 会在本地打开可浏览的书。`build` 把 HTML 生成到 `docs/book/`，这个目录不提交。

这里讲设计和类型，不代替 `cargo doc`。

## 阅读主题

- `theme/reading.css`：纸色／暗色配色、排版字号、侧栏与顶部工具栏等基础阅读布局。
- `theme/diagrams.css`：章节天头铭牌、SVG 架构图容器及正文轻量重点标记样式。
- `theme/svg-figures.js`：统一存放侧栏徽章、各章天头 SVG 示意图及状态机矢量图资源。
- `theme/navigation.js`：增强侧栏书名与编号目录、顶部工具栏及章节导航。
- `theme/content-enhance.js`：挂载章节天头、将 `→` 流程文本块自动编译为 SVG 架构流程图，并做克制的词头与重点提示微排版。
- `theme/theme-names.js`：设置主题的中文名称。

修改主题后运行 `mdbook build docs`，再检查桌面和手机宽度下的目录开关、搜索、主题切换及章节跳转。不要直接修改 `book/` 内生成的文件。
