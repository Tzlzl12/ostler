# 文档

用 mdbook 管理。章节在 `src/`，目录在 `src/SUMMARY.md`。

在仓库根目录：

```sh
mdbook serve docs
mdbook build docs
```

`serve` 会在本地打开可浏览的书。`build` 把 HTML 生成到 `docs/book/`，这个目录不提交。

这本书讲设计，不代替 `cargo doc`。
