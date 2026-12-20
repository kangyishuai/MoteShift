# 版本、发版与发布

**当前为开发构建，0.0.0 不能发版。** CI 执行仓库检查、临时源码包演练与两端的临时开发包验证。没有自动建立标签、上传制品、改系统设置、分发签名或发布市场的工作流。发布需要针对具体版本的明确授权。

## 开发包验证

Mac 和 Windows 的检查机在完整检查之后，离线重用调试构建，演练[桌面打包](../../tools/build_desktop.py)。程序、图标、依赖声明和 Mac 包描述及签名文件必须齐全。只允许指定的普通文件。独立解压后逐项核对相对路径、长度、SHA-256、架构和启动自检。Mac 使用本地临时签名，要求原生 ARM64 和部署版本 14.0。Windows 按 [PE 格式](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format)核对 x64、PE32+ 和启动子系统，调试版为控制台，优化版为图形窗口。每次自检从新的空目录启动，避免依赖项目路径。开发包随临时目录清除，CI 不上传二进制。

打包自检后重新核对解压副本和归档。保留制品时，提交标识复查完成后、移动到交付目录前，核对程序、ZIP、原校验值与所有附加文件。预期外的文件或字节变化会使这一批失败。只有手动指定[解压后重开](desktop.md)才会额外运行两组隐藏循环。测量文件独立于 ZIP，不是安装、升级、真实托盘或外设验收证据。回退时可直接省略测量选项。

保留开发包前，在干净检出上提取完整提交，交付前复查同一提交和工作区状态。若起初没有可标注的提交，只生成独立的本地编号。临时验证不需要 Git。打包脚本不采用调用方传入的源码编号。压缩前和解压后各用错误编号和实际编号运行原生自检，要求前者明确拒绝，后者的源码标识、平台、架构和构建模式均匹配。目录末段取包内程序摘要前十位。并发编译替换共享文件不会改用另一个程序的摘要。

只验证本次可信构建生成的归档。不能用该流程验证来源未知的安装包。调试版通过后，正式候选仍需单独验证优化版本、分发签名、公证、真实安装、升级、卸载和权限。Linux 只验证工程及共享逻辑。

[独立编辑器扩展](editor.md)的 VSIX 使用单独清单，开发构建只检查来源、能力、文件结构和解压内容。它不进入桌面 ZIP 或正式发布清单。人工核对当前 VS Code 的安装、实际写入、退出、升级和卸载前不能算作已验收。没有市场发布或签名授权。

## 发版前

1. 从通过 CI 的 main 切短分支，确定版本与兼容范围。按 [SemVer](https://semver.org/) 分别记录修复、兼容新增和不兼容变化，预发布用 `1.2.3-rc.1` 这类格式。应用、用户数据、传输协议、模板与插件独立版本。将版本与对应 CHANGELOG 项在同一 PR 更新。
2. 在候选提交锁定依赖和构建环境。记录实际 Git 提交、工具链、依赖清单和来源、许可证、最低 OS、开发签名与正式签名区别。不能把调试构建当最终包。[本机构建命令](desktop.md)仅用于开发验证，不会自动签名发布。
3. 对同一提交在授权的干净机器上分别构建 macOS arm64、Windows x64。Mac 按实际渠道核验 [Developer ID 与公证](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)。Windows 核验[包签名](https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview)、时间戳和发行者。驱动如引入须按[硬件签名要求](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-reqs)另审，不能关闭安全启动。
4. 安装最终签名包，按[验收计划](../verification/README.md)完成冷启动、两端真机、升级、覆盖、回滚、卸载和断电恢复。复核隐私、依赖与权限差异。签名后计算完整文件 SHA-256。任何改动都生成新摘要并重测。
5. 在 Git 外的本机目录保存候选与 `manifest.json`。从候选提交的干净检出运行 `python3 tools/dev.py check`、`python3 tools/dev.py source-check` 和 `python3 tools/dev.py release-check --manifest local/release/manifest.json`。准备期最后一条预期拒绝。预检只能证明清单格式与文件对应，不能代替证书真实性和证据内容复核。

## 清单约定

顶层只含 `version`、`commit`（40 位小写提交号）与 `artifacts`。各层级禁止重复字段。版本数字不带多余前导零，准备版本及其预发布号均不可用。`artifacts` 必须同时包含 `macos-arm64` 与 `windows-x64`。每个目标都是以下三个字段的对象。

| 字段 | 要求 |
|---|---|
| name | 同目录下的普通文件，名称如 `MoteShift-1.2.3-rc.1-macos-arm64.dmg`。Mac 使用 dmg 或 pkg，Windows 使用 msix、msi 或 exe |
| sha256 | 最终文件的 64 位小写十六进制摘要，不能以临时包代替 |
| evidence | 按 hardware、upgrade、rollback、privacy、signature、permissions 逐项给出独立编号，如 `EV-20261219-MAC-01`。日期须有效，两端 12 个编号不得重复。同一报告可分章节编号。模板见[验证记录](../verification/evidence-template.md) |

由另一位复核者对照原始证据和签名日志，检查提交、版本和附件一致。保密证据只给脱敏结论。不通过的版本禁止发布。没有真机结果的目标不能写成已支持。

## 发布与恢复

1. 明确审核目标版本、发行说明、支持范围、已知限制、升级与回退指引。维护者确认后，签署对应提交的 `vX.Y.Z` 或预发布标签，创建 **草稿**，上传双端制品、校验和、组件与许可说明。签名凭据只在受保护环境提供，不能进入 PR 任务。
2. 发布前从草稿重新取包，独立核对字节和签名。预发布明确勾选，稳定版另行确认。启用[不可变发行](https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases)时，必须在发布前放齐附件。禁止覆盖已有版本或移动已发标签。
3. 发布后使用公开下载地址复核附件与校验和。更新渠道先小范围手动启用。监测启动故障、错投、音频异常和权限变化，只使用经同意的脱敏记录。
4. 出现误投、误批、数据泄露、无法恢复或签名异常，立即暂停分发和升级推荐，发布风险提示。二进制与兼容快照一起回退。无法安全降级时停用相关能力，发布更高修订号的修复包。记录影响范围与回归证据。不得借回滚恢复撤销的信任或重放旧任务。
