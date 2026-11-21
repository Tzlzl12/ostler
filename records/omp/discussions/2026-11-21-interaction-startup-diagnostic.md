# interaction 演示真实启动失败

已确认：继续使用固定的 greeter、uppercase 包和同一个启动流程。默认成功；单独传 `--low-memory` 时将每个线性内存限制为 1 字节，由宿主匹配 `ActivationFailed` 展示阶段、实例、原始错误和回滚清理情况。保留失败退出状态，stdout 只用于成功业务响应。不修改库 API、组件或默认配置，不启用 Profiler 或注入 Publish 故障。

无待决设计；运行默认和故障两条路径验证。
