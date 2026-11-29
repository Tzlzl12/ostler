# 命令行

命令行工具是这个库的一个使用者。二进制名字叫 `kernel`。它负责参数、输入输出和进程退出。依赖怎么选、实例怎么停，规则在库里。你的程序可以完全不用它。

普通构建只构建库。要这个命令行，得单独构建它。

| 命令 | 做什么 | 不做什么 |
| --- | --- | --- |
| `package` | 把编译好的模块打成目录里的 `plugin.toml` 和 `plugin.wasm` | 不调用构建工具，不执行插件 |
| `generate-client` | 按目录包里的声明，生成一份按字节调用的客户端源码 | 不运行插件 |
| `inspect` | 给人看声明。可以输出 JSON | 不证明这份包能跑起来 |
| `call` | 按一份运行配置启动、调用一次、再显式停止 | 不留下长期运行的服务。进程退出，实例就没了 |
| `tools` | 从工具配置发现包，列出能力、方法和可用的输入 schema | 只读取声明 |
| `run` | 从工具目录选择命令，按需启动依赖、调用一次并停止 | 提示与输入校验在启动前完成 |

`inspect` 只看声明。声明合法，不表示组件能编译、接口匹配，或者初始化会成功。要知道能不能跑，得真的装、真的启动。

`call` 是一次短的运行：起来，调一次，停下。适合试一个包，不适合当成你的服务。跨命令共享实例、远程管理，都还没有。这个程序也不该变成一个一直停在后台的服务。

## 发现命令

在仓库根目录把下面的配置保存为 `tools.toml`，并从这里运行已构建的 `kernel`。

```toml
format_version = 1
collections = ["crates/ostler/examples/packages/plugins.toml"]
```

```sh
kernel tools --tool-config tools.toml
kernel tools --tool-config tools.toml --json
```

`--tool-config` 指定工具配置文件。所有相对路径以该文件的父目录为基准。

| 配置字段 | 包来源 |
| --- | --- |
| `collections` | 已生成的集合索引文件 |
| `packages` | 显式列出的单个包目录 |
| `plugin_dirs` | 搜索目录。只发现直接子目录中带 `plugin.toml` 的包 |

同一目录包或同一索引路径重复列入时会去重。不同来源声明相同的包 ID 和版本会报错。包可以用同目录下的 `commands.toml` 描述输入、输出和 JSON 参数。`tools --json` 返回 `tools` 数组，含包 ID 和版本、能力及版本、方法和可用的 `input_schema`。

## 单次执行与交互

```sh
kernel run --tool-config tools.toml \
  --capability example:greeter --method greet --data Ada

kernel run --tool-config tools.toml --interactive
```

默认模式要求提供 `--capability` 和 `--method`。同一命令有多个匹配项时，可先用 `--plugin <package-id>` 缩小范围，再用 `--plugin-version <semver>` 选择确切版本。`--interactive` 可以在调用前按菜单选择目标并补齐输入，调用结束后退出。

- 声明 JSON 输入的命令接受多个 `--arg key=value` 或一个 `--json-input '<object>'`，两者互斥。字段按声明解析为字符串、64 位有符号整数或布尔值。缺少必填字段、重复或未知字段、类型错误都会在加载 Wasm 前报错。选填字段缺省时补上声明的默认值。显式 `--json-input` 始终按完整对象校验。
- 其余命令接受 `--data <text>`、`--input-file <path>` 或 `--stdin`，这三项互斥。默认模式省略输入时发送空字节。`--interactive` 省略原始输入时会提示输入一行，与 `--stdin` 互斥。
- `run` 只启动目标插件和解析出的依赖，调用后尝试停止本批实例。若响应声明为 UTF-8 或 JSON，会先验证编码。成功响应原样写入 stdout，不追加换行。提示、日志和错误写到 stderr。

退出码 `0` 表示成功，`1` 表示操作失败，`2` 表示命令行用法错误。需要按类型处理失败时，使用库返回的错误。
