# mdbook 设计说明

日期：2026-11-13。

## 实现内容

新增 `docs/`，用 mdbook 管理一份给不了解项目的人看的设计说明。重点是为什么这样切边界、主要类型各自代表什么、一次启动怎么走。其余章节覆盖调用、停止、配置授权、作者接口、CLI 角色和明确不做的事。根 README 只加了入口。生成的 HTML 不入库。

## 涉及文件

- `docs/book.toml`、`docs/README.md`、`docs/src/`
- `README.md`、`.gitignore`
- `records/omp/discussions/2026-11-13-mdbook-docs.md`

## 验证结果

`mdbook build docs` 成功，HTML 写到 `docs/book/`。该目录已被忽略，未进入本次提交。

## 遗留问题

无。未实现的候选发现和按需编译在书中标明为尚未实现，没有写成现有接口。
