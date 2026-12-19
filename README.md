# 轻遥 MoteShift

[![CI](https://github.com/kangyishuai/MoteShift/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kangyishuai/MoteShift/actions/workflows/ci.yml)

用一只小米蓝牙遥控器 2 Pro（RC003），在 Mac 和 Windows 之间切窗口、口述文字、查看编程助手待办。

**项目处于开发准备阶段。** 现有内容包括产品规格、调研证据、验收场景、工程工具和空的 Rust 工作区。没有可下载的客户端。CI 只检查这些准备材料，设备和服务兼容性均待实测。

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
| 开发与维护 | [贡献指南](CONTRIBUTING.md) · [首轮验证计划](docs/engineering/roadmap.md) · [文档导航](docs/README.md) |

## 运行仓库检查

安装 Git、Python 3.9 或更新版本和 [rustup](https://rustup.rs/)，在仓库根目录运行以下命令。仓库固定了 Rust 版本，首次运行可能需要下载官方工具链。

```sh
python3 tools/dev.py doctor
python3 tools/dev.py check
```

Windows 可使用 `py -3 -X utf8 tools/dev.py check`。只检查规格和文件边界可用 `python3 tools/dev.py verify`。上述命令不会连接遥控器、读取私人会话、访问模型服务或发布软件。

## 使用边界

个人研究项目，与设备和助手厂商没有从属关系。参考项目用于查证协议和使用体验，产品实现、素材和测试独立创作。公开可见范围与授权说明见[权利与来源](RIGHTS.md)。请按[安全报告说明](SECURITY.md)私下报告可能泄露数据或越权的问题。
