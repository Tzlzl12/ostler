# CLI 整数参数的 Schema 边界

[`CommandDescription::input_schema`](../crates/cli/src/host/description.rs#L152) 为整数属性生成 `"type": "integer"`。[`Parameter::parse_text` 和 `Parameter::validate_value`](../crates/cli/src/host/description.rs#L186) 分别用 `parse::<i64>()` 和 `Value::is_i64()` 约束实际输入。整数属性缺少上下界时，读取 `tools --json` 的客户端可能接受 `9223372036854775808`，而 `run` 会在启动 Wasm 前拒绝该输入。

## 拟定契约

在整数属性上添加 JSON 数值 `"minimum": -9223372036854775808` 和 `"maximum": 9223372036854775807`，均为包含端点的边界。保留属性的 `type`、`description`、`default`、对象的必填项与额外属性规则。运行时继续按有符号 64 位整数表示校验。JSON Schema 的 `integer` 可把 `1.0` 视作整数，当前 `--json-input` 的 `Value::is_i64()` 仍要求整数表示。本次 Schema 边界调整用于描述取值范围。

## 验收与落地

1. [`tools` 的完整 JSON 断言](../crates/cli/tests/tools.rs#L142) 中，整数 `port` 属性包括上述两个数值边界，并保留 `8080` 默认值。完整断言同时覆盖字符串、布尔属性和无描述命令的原始输出。
2. [`run` 的 JSON 参数验收](../crates/cli/tests/run.rs#L161) 可用回显包验证 `--arg` 和 `--json-input` 接受 `i64::MIN`、`i64::MAX`；刚越过任一端点时应在启动 Wasm 前拒绝。建议在断言中保留完整十进制输入，避免通过浮点数构造边界。
3. 总指挥更新验收断言后，由实现侧修改 `input_schema`。用 `scripts/cargo-safe test -p kernel-cli --test tools --test run --locked` 验证，Schema 与验收作为同一独立提交交付。
