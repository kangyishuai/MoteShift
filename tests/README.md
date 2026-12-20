# 设计反例与工具测试

[核心契约与故障注入](../docs/verification/model-checks.md)使用真实 Rust 对象枚举操作顺序，与下方固定回放分开统计。

[contracts.json](contracts.json) 为四条安全规则提供版本化的合成案例。每行案例只描述必要条件、顺序事件和待观察的计数。没有真实窗口、账号和录音。名称是测试事件，不对产品协议作承诺。

- 第 2 版样例的 `context` 描述环境，`setup` 是初始条件。按 `events` 从左到右执行。含有 "late" 的事件属于上一轮。
- `expect` 只记录整数计数。确认键直通用例只要求应用撤下提示，物理键能否被拦截另做实测。取消类计数从各端获知终止或租期结束算起。`new_upload` 为作废后新提交的音频片段数，`late_delivery` 为交给接收者的迟到片段数。
- 批次案例的 `early_write` 只统计完成或确认之前的自动写入。`blocked_sessions` 为待核对的会话数。`other_allowed` 为另一会话能成功提交的动作数。不能把两个同名标题当作一个会话。
- `python3 tools/dev.py m0` 启动[独立验证程序](../tools/replay.py)，只向 [Rust 回放器](../crates/moteshift-core/examples/m0-replay/main.rs)传递规则、初始条件与事件。案例编号、描述、期望结果均不进入子进程。每案重新建立 1,000 次相同环境，结果不一致直接失败。Python 逐项检查计数，期望零次也不能缺项。固定输入重复仅检查确定性。
- [Rust 集成测试](../crates/moteshift-core/tests/policies.rs)直接调用策略，覆盖同名请求、失效、忙闲转换与恢复。其他同目录测试覆盖帧顺序、取消、收件人和时间间隔。Python 单测负责验证工具。回放中的模拟宿主、模拟对端与虚拟时间都不能代替真实平台。

针对 Claude Code 的进程测试用固定 Rust 编译器在独立临时目录构建[自有测试程序](../crates/moteshift/tests/support/agent_listing.rs)。只启动该程序，不读取真实助手的配置、会话或程序。覆盖完整列表、异常退出、超限、超时、取消、程序替换和后代进程仍持有输出管道。

[模拟 ACP 宿主](../crates/moteshift/tests/support/session_list.js)由隔离进程运行，测试目录含虚构的包、配置和会话。只核对请求种类、页序、终止和任务账目，不运行真实 DeepSeek Harness。

## 怎么核对反例

- [工具规则](../tools/contract_rules.py)独立规定必需的案例、场景、事件顺序和预期计数。更新语义时先改设计与反例，观察旧规则报错，再审查规则本身。工具测试会逐个翻转计数，并故意改错场景或时序。
- 面板隔离失效时，分别记录本机和远端 Enter。按下前就无法隔离时只检查轻遥主动撤销提示，不能假定系统原键被拦下。
- 可控路径的 `auto_send` 只记轻遥自动发出。外部直发样例中假宿主收到前半句，释放热键导致 `host_submit` 为 1。此时仍要求新增上传和交付为零，如实报告，不能声称撤回。
- 旧批撤权后，`new_transfer` 包含向整理服务的提交，`old_history` 和 `old_draft` 只记禁留的旧批。助手的 `new_submit` 只记原会话中新获接收的操作，另一会话另计。会唤醒任务的查询也会推进任务，禁止用来探测状态。

首个行为失败已纳入 [input.rs](../crates/moteshift-core/tests/input.rs) 的回归测试。面板失效、松开后才到达的连发曾走原生路径，实际得到 `Native`，预期 `Suppress`。修订后保留这次动作的归属，直到新的真实按下。禁止把这一假设自动带到未证明隔离能力的适配器。更多实测条件见[验收计划](../docs/verification/README.md)。
