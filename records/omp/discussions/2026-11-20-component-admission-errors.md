# 组件准入错误的分类

背景：无效 Wasm 与缺少 guest 导出的合法组件原先均返回 `Error::Abi`。关闭 Profiler 后，直接安装及包报告的消费者只能解析底层报错来区分二者。

已确认：在原错误边界拆分 `ComponentCompile(String)` 与 `ComponentAbiMismatch(String)`；宿主自身注册 linker 接口失败使用已有 `Runtime`。底层文本供展示，不作分类依据。删除旧变体，不加报表字段、错误类型层次或 example。不改变包的登记和启动行为。

无待决设计。实施时同步迁移 tracing 类别、直接安装与包加载断言，在不开启 Profiler 的场景验证。
