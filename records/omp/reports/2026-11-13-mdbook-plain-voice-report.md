# 设计说明改成日常说法

日期：2026-11-13。

## 实现内容

设计说明按「一家店」重写。标题改成能单独看懂的判断。正文先用外聘师傅、传菜口、班表、箱子、工牌讲清概念，再附上代码里的名字。去掉用示例插件和代码片段讲解的写法。

## 涉及文件

- `docs/src/` 各章与 `SUMMARY.md`
- `docs/book.toml`、`docs/README.md`
- `records/omp/discussions/2026-11-13-mdbook-plain-voice.md`

## 验证结果

`mdbook build docs` 成功。

## 遗留问题

无。源码级参数和报错细目仍以 `cargo doc` 为准。
