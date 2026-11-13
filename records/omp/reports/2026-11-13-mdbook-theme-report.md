# mdbook 阅读样式

日期：2026-11-13。

## 实现内容

给设计说明加了一套阅读样式。白天是暖纸色，夜间是暖炭色，不再用默认的纯黑白和冷海军蓝。侧栏只保留章节，页内小标题不再挤进侧栏。左右大箭头改成文末的小翻页按钮，避免压住表格。

## 涉及文件

- `docs/theme/reading.css`
- `docs/theme/theme-names.js`
- `docs/book.toml`
- `records/omp/discussions/2026-11-13-mdbook-theme.md`

## 验证结果

`mdbook build docs` 成功。在 1440 宽的纸色、暗色，以及 390 宽的手机宽度下看过正文、表格和代码块。行内代码不再被撑成大块。主题菜单显示为「跟随系统 / 纸色 / 暗色」。

## 遗留问题

无。Rust / Coal / Ayu 仍在样式表里，只是菜单里藏掉了，避免一切回旧皮肤。
