# 单独演示运行实例复用

现有 `assembly_choices` 解释提供者选择，`artifact_unload` 解释编译制品释放；两者都不展示跨批次的实例所有权。新增 `examples/existing_provider.rs`：宿主先启动 formatter，只授权复用这一个实例，向后续装配请求提供该 ID，查看 greeter 计划，调用后停止新批次。用原 formatter 再执行一次转换，最后由宿主停止它。

使用固定 uppercase、greeter 交付包和公开 API；不改库、WIT 或 guest，不增加依赖。无待决事项。验收为实跑示例，观察计划中启动和复用的对象、两次业务输出及最终停止结果。
