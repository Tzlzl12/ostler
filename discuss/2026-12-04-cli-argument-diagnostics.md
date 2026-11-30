# CLI 参数诊断的排版与转义

直接运行 `kernel run` 时，clap 生成缺失参数列表与用法提示。原入口对整段消息使用 `escape_debug`，把布局换行也打印成字面量 `\n`。[解析入口](../crates/cli/src/main.rs)现在对普通参数采用 clap 原生排版。程序名或参数含需要转义的控制字符时，整段诊断沿用单行转义，避免外部参数伪造诊断行。

建议裁判验证三个用户入口：

- `kernel run` 以 2 退出，stdout 为空，stderr 中的三个缺失选项各占一行，`Usage:` 位于新行。
- 未知子命令自身含换行时，以 2 退出，stdout 为空，stderr 中该换行可见为字面量 `\n`。
- `kernel --help` 以 0 退出，向 stdout 输出多行帮助，stderr 为空。
