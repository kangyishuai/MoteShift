# 开发与协作

## 本机准备

从可信源克隆仓库，按 [Rust 安装说明](https://www.rust-lang.org/tools/install)准备 rustup，确保 Git、Python 与 [Node.js](https://nodejs.org/) 20 或更新版本可用。编辑器测试只调用 Node.js 内置模块，不需要 npm 安装、VS Code 或真实文件。工具脚本兼容 Python 3.9 及以上，建议使用仍获安全维护的 Python 3.12。Rust 版本以 [rust-toolchain.toml](rust-toolchain.toml) 为准。

- macOS 需要 Apple Silicon 和 Command Line Tools。正式打包和签名时另验 Xcode 与 Developer ID。
- Windows 需要 x64 MSVC 构建工具和 Windows SDK。全程保留安全启动。普通工程检查不需要管理员权限、蓝牙、显卡或音频设备。
- Linux 用于可移植逻辑和仓库工具检查。产品支持范围仍为前述两个桌面平台。

```sh
git clone https://github.com/kangyishuai/MoteShift.git
cd MoteShift
python3 -B tools/dev.py doctor
python3 -B tools/dev.py check
```

Linux CI 从 [Node.js 24.22.3 官方发布页](https://nodejs.org/en/blog/release/v24.22.3)锁定 x64 归档和 SHA-256，按[专用脚本](tools/ci_node.py)只取本次任务使用的 Node。完整检查仍验证启动程序的权限。不会修改共享运行器或本机已有安装。替换版本时同步发布页、下载地址、摘要和负例。移除这一步前须确认运行器已有可信的 Node。

已在当前终端准备好可信的 x64 MSVC 和 Windows SDK 时，可按[独立验键编译说明](docs/verification/m0-runbook.md)让本机检查直接使用这套工具。无需更改系统环境。CI 继续使用标准安装。

Windows 将 `python3` 换为 `py -3 -X utf8`。工具脚本只依赖标准库。若本机有可信的项目独立工具链，脚本可使用 `local/tools/cargo` 和 `local/tools/rustup`。CI 忽略该目录。首次按固定版本安装组件需要访问 Rust 发行站点。不要运行来源不明的本地二进制。

## 日常命令

| 命令参数，前缀为 `python3 tools/dev.py` | 检查内容 |
|---|---|
| `doctor` | Git、Python、Node.js、Rust 主机目标、Cargo、rustfmt 和 Clippy |
| `verify` | [功能核对表](docs/verification/coverage.md)与场景对应、Git 索引中已有路径的工作区内容、需求原文、场景关系、反例清单、本地链接、工作流引用和隐私提示 |
| `staged` | 读取暂存区真实字节，可识别工作区改过但暂存区未改的敏感内容 |
| `ui-check` | 依照桌面程序的顺序拼接并解析普通页和自测页脚本。只需 Python、Node 和源码，不启动客户端 |
| `test` | 桌面脚本语法、仓库工具单元测试和编辑器离线测试，含正向与拒绝样例 |
| `build` | 离线构建全工作区，保留默认调试符号。与 `fast` 和 `check` 共用项目环境，避免切换 Python 和终端时 SDK 设置变化引起的重新编译 |
| `fast` | 日常离线反馈，先检查桌面脚本，再检查格式、工作区所有目标并运行核心测试，提交前仍须 `check` |
| `lean` | 可选离线调试构建，去掉第三方依赖的调试信息，使用独立目录 `target/lean` |
| `lean-check` | 在相同精简目录检查工作区所有目标，不生成最终应用程序、不运行测试 |
| `lean-test` | 在同一目录按相同配置运行整个工作区的默认功能测试。不会省掉编辑器联调和桌面单元测试 |
| `rust` | 格式检查、Clippy、工作区测试与文档构建，使用锁文件 |
| `m0` | 逐案输出离线回放计数，并运行当前系统原生工具的合成自测。没有硬件访问 |
| `check` | verify、test、rust 和 M0，未提交的新文件需先选择性加入 Git |
| `history-check` | 检查 HEAD 的全部可达提交，含中间版本的文件、路径与提交说明。需要完整克隆 |
| `source-check` | 检验已提交 HEAD 的临时源代码包，结束后自动清理 |
| `release-check --manifest <路径>` | 只检查发布清单、证据引用与制品摘要。准备版本必须失败 |

需要按键或蓝牙实测时单独查阅 [M0 复测指南](docs/verification/m0-runbook.md)。日常流程不启动实机测试。

## 首次推到公开仓库之前

1. 先审阅 [.githooks/pre-commit](.githooks/pre-commit) 与 [.githooks/pre-push](.githooks/pre-push)。没有现成钩子时可运行 `git config --local core.hooksPath .githooks`。撤销用 `git config --local --unset core.hooksPath`。已有钩子应保留并按需串接。换电脑或重新克隆后需重新配置。
2. 从[官方发行](https://github.com/gitleaks/gitleaks/releases)取得经校验的 Gitleaks，放在 PATH 或受信任的本地 `local/tools/checks/gitleaks`。运行 `python3 tools/dev.py history-check`。确认既检查了项目隐私规则，也看到了 Gitleaks 的扫描结果。未安装时脚本明确提示只做了前者。可独立运行 `gitleaks git --redact --no-banner --ignore-gitleaks-allow --log-opts=HEAD .`。
3. 确认当前分支、提交身份、远端地址和实际目标。钩子按 Git 传入的每个引用检查待推送历史，包括非当前分支和之后被删除的文件。新建引用或本机缺少远端基线时检查完整可达历史。之后的 `check` 仅验证当前工作区。没有钩子时逐个检出待公开分支并重复检查，避免一次推未审查的引用。
4. CI 对分支推送、面向 main 的 PR 和手动运行分别重查。推送后内容已可公开访问，不能等 CI 发现泄露。扫描工具无法证明文件适合公开，仍需逐项审查来源、隐私和授权。出问题立即按[安全报告说明](SECURITY.md)处理。

暂存区和历史检查分别使用一次 [Git 批量读取](docs/verification/build-performance.md#提交和推送检查的用时)，每个对象都要核对编号、类型和长度。报告读取异常时，应先检查克隆是否完整、磁盘与本机 Git 是否正常，恢复后重新执行原检查。避免用工作区文件替代索引内容。

## 一次变更怎么走

1. **定范围。** 问题或任务描述写清复现、需求编号、关联场景、正向结果、反向约束和不做的部分。安全问题走[私密报告](SECURITY.md)。重大决定先写简短 ADR。
2. **开短分支。** 从最新 `main` 开 `feat/<topic>`、`fix/<topic>`、`docs/<topic>` 或 `chore/<topic>`。一个分支处理一个明确问题。
3. **先记录失败。** 使用假时钟、测试窗口和合成消息。补充失败、取消、重连、过期和权限变化。实现只覆盖当前任务。涉及外设的真实验证单列。
4. **验证后提交。** 逐个选择文件。运行 `git diff --cached --check`、`python3 tools/dev.py staged` 与 `python3 tools/dev.py check`。提交标题使用 `type(scope): 简短动宾短语`，例如 `fix(audio): 丢弃取消后的尾帧`。正文说明兼容性、影响和回退。
5. **发起 PR。** 采用[模板](.github/pull_request_template.md)，说明实际验证与未测项。行为变化同步 [CHANGELOG](CHANGELOG.md)。有新依赖就记录来源、许可证、版本、锁文件及删除方法。删除用户数据、扩权、签名和发布独立确认。
6. **评审合并。** 先看误操作、隐私与恢复，再看性能、维护与格式。关键路径应独立复核，自动报告不能代替维护者判断。要求 Gate 成功、讨论解决、分支最新。使用 squash，保留需求和证据引用。合并后核对主分支 CI。回退使用单独 revert PR，不重写公开历史。
7. **阶段结束。** 补充回归结果与未决事项，已关闭需求须有对应证据。未验收的内容维持关闭或实验状态。只有[发布流程](docs/engineering/release.md)能把已验证版本对外交付。

## 日常迭代

只改桌面脚本时可以先运行 `python3 -B tools/dev.py ui-check`。[合并后的脚本](docs/verification/build-performance.md#桌面脚本的报错等待)即使每个文件单独检查都正常，也可能发生重复声明。此命令不执行页面。`fast`、`test`、`check` 和推送前检查已包含这一步。运行失败时先检查提示的文件与行号，再运行完整检查。

初次准备可先运行 `cargo fetch --locked`。常规开发构建用 `python3 -B tools/dev.py build`。在 Mac 上保持同一解释器和 SDK 设置。直接运行 Cargo 和通过系统 Python 调用 Cargo 时，`SDKROOT` 的有无可能[触发额外编译](docs/verification/build-20261226.md)。不要覆盖已选择的 SDK。离线迭代使用 `python3 -B tools/dev.py fast`。若缺少本机依赖，先在允许联网的环境准备依赖。要缩减第三方符号，可单独运行 `python3 -B tools/dev.py lean`。接着用 `python3 -B tools/dev.py lean-test` 和 `python3 -B tools/dev.py lean-check` 复用这套依赖。

只需定位到项目源码行时，可在这三个精简命令后都加 `--line-tables-only`。例如下面这组命令使用独立的 `target/lean-lines`，会少掉变量等调试信息。不同配置分别占用磁盘和首次构建时间，日常按调试需求选一种即可。

```sh
python3 -B tools/dev.py lean --line-tables-only
python3 -B tools/dev.py lean-test --line-tables-only
python3 -B tools/dev.py lean-check --line-tables-only
```

[两端四轮计时](docs/verification/build-20261226.md)表明，Windows 只需行号时可优先试这一组。Mac 的两类编辑后重建未见稳定收益，保留普通配置即可。保持相同调试配置有利于复用现有依赖。不要为了切换配置清空日常缓存。

如果需要跟进第三方代码调试，可直接使用普通 `cargo build --locked` 和 `cargo test --workspace --locked`。各命令用途与[构建耗时对照](docs/verification/build-performance.md)分开说明。提交、推送、CI 与发布没有快捷放行入口。

改动构建与测试流程前，先固定受信任的源代码提交、工具链和并发。用 [编译计时](tools/build_bench.py)和[复算工具](tools/build_report.py)检查同等工作量。需要比较日常命令的等待时间时使用[反馈计时](tools/feedback_bench.py)。后者只在临时检出运行，分别记录预热、各轮时间和测试范围，不以少跑测试换算编译提速。
