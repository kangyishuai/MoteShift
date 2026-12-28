# 轻遥 MoteShift

[![CI](https://github.com/kangyishuai/MoteShift/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kangyishuai/MoteShift/actions/workflows/ci.yml)

用一只小米蓝牙遥控器 2 Pro（RC003），在 Mac 和 Windows 之间切窗口、口述文字、查看编程助手待办。

**单机和双机客户端均可本机构建，硬件验收尚未完成。** [逐项查看功能范围和待验证条件](docs/verification/coverage.md)。

在一台 Mac 上，桌面开发包已读到四个方向键和 OK，完成一次有完整读数的遥控器试音，另观察到按住取消后无成功报告。前台实验中面板确认 1 次，背景假草稿收到 0 次回车。普通权限独占失败，后台确认保持关闭。

这只遥控器从 Windows 连回 Mac 后，客户端又完成了一次[本机听写](docs/verification/m0.md#mac-重连与本机听写)。固定短句的首尾、11 个汉字和标点都与预期一致，清理后草稿仍为空。这只覆盖一段普通听写。

在一台保持安全启动的 Windows 电脑上，客户端收到了遥控器五键。另起一轮只按直连键盘 ↑，窗口计 1 次，遥控器计 0 次。此前独立工具有一次来源异常，原因仍待复查。Windows 试音曾在准备时中断。后续两轮分别收到 199 和 240 包声音，都确认了松键，另一次按住取消未见报告。两轮首包分别等待 99.3 和 175.912 毫秒，首尾词及稳定性仍待查。

在这两台电脑上，轻遥已按[正式配对流程](docs/verification/m0.md#双机客户端现场核对)保存并读回身份。Windows 主动连接，两个方向各收一份测试草稿。两端都核对了收件回执，采用后撤回。另用[独立工具](docs/verification/m0.md#双机现场核对)核过双向合成标记。断线、撤权、真实音频转接和远程按键防重仍待实测。

[托盘静置一天](docs/verification/tray-day.md) · [真实托盘资源](docs/verification/tray.md) · [关窗内存对照](docs/verification/regular-memory.md) · [两端开发包核对](docs/verification/m0.md#两端开发包离线核对) · [阅读本轮证据](docs/verification/m0.md) · [复测方法与限制](docs/verification/m0-runbook.md) · [当前技术决定](docs/decisions/0004-m0.md)

[构建和使用桌面客户端](docs/engineering/desktop.md)。支持前台窗口选择、[遥控器本地试音](docs/engineering/dictation.md)、[听写与校对](docs/engineering/dictation.md)、[可选的 VS Code 接收端](docs/engineering/editor.md)、草稿、[助手待办与受限入队](docs/decisions/0007-assistants.md)、[本机状态提示](docs/engineering/activity.md)、[双机前台互联与临时待办](docs/engineering/link.md)、提示词、可迁移设置和[阶段诊断](docs/engineering/diagnostics.md)。硬件兼容性按实测范围判断。无正式发行。后台改键与自动审批保持关闭。

## 希望怎么用

- **切电脑**时只换控制目标，遥控器不重新配对。与 UU 远程并用时，每个键只选一条路径。
- **按住说话**时记下原目标，松手保留尾音。说到一半换了窗口，文字留在原草稿。聊天、终端、助手与跨机内容默认先预览。
- **跳到待办**只做定位。回答、发送、批准和中断各自确认。处理失败时保留能安全恢复的内容。

第一阶段关注 Apple Silicon macOS 与 Windows x64，Windows 保持 Secure Boot。原生按键、遥控器麦克风、双机传输和助手控制分开验证。其他遥控器、电视、硬件盒与公网中继不在当前范围内。

## 从哪里开始

| 想看什么 | 入口 |
|---|---|
| 设计与限制 | [产品基线](docs/product/overview.md) · [四条安全规则](docs/product/safety.md) |
| 按编号核对 | [72 项需求](docs/product/requirements.md) · [37 组验收场景](docs/verification/scenarios.md) |
| 设备与语音 | [RC003、UU 和音频](docs/product/devices.md) · [五个助手与模型服务](docs/product/agents.md) |
| 技术取舍 | [架构与边界](docs/engineering/architecture.md) · [决定记录](docs/decisions/README.md) |
| 开发与维护 | [贡献指南](CONTRIBUTING.md) · [开发与验收计划](docs/engineering/roadmap.md) · [文档导航](docs/README.md) |

## 运行仓库检查

安装 Git、Python 3.9 或更新版本、[Node.js](https://nodejs.org/) 20 或更新版本和 [rustup](https://rustup.rs/)，在仓库根目录运行以下命令。仓库固定了 Rust 版本，首次运行可能需要下载官方工具链。

```sh
python3 tools/dev.py doctor
python3 tools/dev.py check
```

Mac 需要 Command Line Tools，Windows 需要 Visual Studio C++ x64 构建工具和 Windows SDK。Windows 可使用 `py -3 -X utf8 tools/dev.py check`。逐案查看回放结果可用 `python3 tools/dev.py m0`。只检查规格和文件边界可用 `python3 tools/dev.py verify`。上述命令不会连接遥控器、读取私人会话、访问模型服务或发布软件。

## 使用边界

个人研究项目，与设备和助手厂商没有从属关系。参考项目用于查证协议和使用体验，产品实现、素材和测试独立创作。公开可见范围与授权说明见[权利与来源](RIGHTS.md)。请按[安全报告说明](SECURITY.md)私下报告可能泄露数据或越权的问题。
