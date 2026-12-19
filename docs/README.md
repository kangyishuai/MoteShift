# 轻遥文档导航

从[产品基线](product/overview.md)开始。想看结论可先读第一页和[四条规则](product/safety.md)。开发前先看[M0 首轮证据](verification/m0.md)，再从[当前计划](engineering/roadmap.md)选择一个可单独验收的目标。

| 文档 | 负责回答的问题 |
|---|---|
| [产品基线](product/overview.md) | 目标用户、日常操作、默认键位、平台差异与技术取舍 |
| [安全规则](product/safety.md) | 哪些动作必须阻止，未知状态怎么处理 |
| [需求表](product/requirements.md) · [功能核对表](verification/coverage.md) | A01 至 I10 的 72 个原始编号、双平台条件、证据与待测点 |
| [设备与 UU](product/devices.md) | 实体键、蓝牙收音、虚拟输入、远控和恢复 |
| [助手与语音](product/agents.md) · [状态提示](engineering/activity.md) · [会话模型](engineering/opencode.md) | 五个助手的实际接口、模型服务和 W01 至 W12 的流程设计 |
| [架构](engineering/architecture.md) · [决定记录](decisions/README.md) | 共享逻辑、平台责任、如何更换实现 |
| [诊断摘要](engineering/diagnostics.md) | 各阶段计时、脱敏范围、导出和验证方法 |
| [编码规范](engineering/coding.md) · [工程安全](engineering/security.md) | 代码质量、权限、依赖与数据生命周期 |
| [M0 首轮证据](verification/m0.md) · [复测方法](verification/m0-runbook.md) | 本机实测、合成案例、失败项、权限和回退方式 |
| [构建速度](verification/build-performance.md) | 同一硬件和工作负载下的对照、取舍、复跑和回退 |
| [核心状态穷举](verification/model-checks.md) | 四条安全规则的可执行条件、范围和反例 |
| [测试计划](verification/README.md) · [37 个场景](verification/scenarios.md) | 单元测试、接口测试、两端实机验证和证据 |
| [发布与恢复](engineering/release.md) | 何时允许正式打包，如何验证、签名和退回 |
| [调研](research/projects.md) · [检索记录](research/queries.tsv) | 哪些结论有来源，哪些只是候选线索 |

## 维护约定

- 需求原文唯一来源为[需求表](product/requirements.md)。T 场景只引用需求编号，R 项目和 L 资料各自编号。新增能力不能复用排除项或既有编号。调整范围需在同一 PR 中记录决定、更新校验基线、样例、场景和变更记录。
- 安全规则优先约束各文档。发现矛盾先按限制更严、可恢复的方式处理，记录分歧再修改，不以旧演示或一次特定机器的成功覆盖当前约束。
- 每条能力区分提议、已决定、已实现、已验证、受限、暂缓。只有注明环境与证据的结果可称已验证。历史模拟、构建通过和接口存在均不等于用户场景成功。
- 公开文档使用 UTF-8、相对链接和稳定的一级标题。产品文案说清用户看到什么、下一步和不确定性。避免直接贴聊天记录和个人环境截图。生成物不作为第二套可编辑来源。
