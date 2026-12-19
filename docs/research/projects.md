# GitHub 调研与源码核查

调研快照取于 2026-12-19。[查询记录](queries.tsv)列出检索式、报告命中数、取回数量、页数和限制。R 表示重点项目，L 表示[资料索引](../product/requirements.md)里的外部依据。

## 一、优先读哪些项目

**先读 Windows 的原键处理，再读 Mac 的唤醒和音频，最后看双机和助手。** 框架、窗口和快捷操作都有可替换方案。若一次确认被系统和软件各执行一次，或者第一句话录不全，后面的功能再多也用不顺。

1. [Remote Buddy Windows](https://github.com/zfdang/remote-buddy-windows) 和 [SayAll Windows](https://github.com/GetSayAll/remote-mic-app-windows)放一起读。前者保留本来就能做的方向和确认，后者有额外采集和原键恢复路径。由两种做法倒推接管的实际代价。
2. [SayAll Mac](https://github.com/HD838A/remote-mic-app)、[OpenRemoteAssistant](https://github.com/ru-gong/OpenRemoteAssistant) 和 [rckeys](https://github.com/kuaner/rckeys) 可以交叉核对设备身份、独占、录音起点、首按和系统原键。普通输入和语音独立掉线的风险尤其重要。
3. [mi_remote_control](https://github.com/godarrenw/mi_remote_control) 的窗口、按键层和输入恢复值得研究。碰到同按不可靠的样机，保留单手顺序入口。
4. 双机问题要拆看三个项目。[Tablet Remote Voice](https://github.com/ru-gong/tablet-remote-voice)提供在 UU 旁另送原声的案例，[remote-voice-input](https://github.com/kxn/remote-voice-input)有焦点失效及断线处理，[SayWarp](https://github.com/CapriceStarStudio/SayWarp)专注双向文本。没有一项单独证明 Windows 接 RC003、UU 看 Apple Silicon Mac、Mac 输入法收声和可恢复的完整组合。
5. [Agent Remote](https://github.com/zexuanw958-svg/agent-remote)可看 Codex 的结构化交互。[DSH 插件](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro)可以看宿主内的按键与默认麦。[AgentRMC](https://github.com/Samuel5945/AgentRMC)可参考多待办。对照能帮助识别哪些看似相同的功能只有快捷键，哪些真的拿到了请求身份。

## 二、搜索过程和数量

| 入口 | 本轮返回记录 | 去重和边界 |
|---|---:|---|
| GitHub 仓库检索 52 组 | 4,304 | 按 GitHub 仓库数字 ID 去重后 1,524 个，其中 823 个带 fork 标记，701 个未标为 fork。按不区分大小写的 owner/repo 复算一致 |
| 议题及 PR 检索 8 组 | 1,749 | 按完整议题或 PR 地址去重为 920 条，出现在 105 个仓库 |
| 提交检索 3 组 | 254 | 同一仓库同一提交 URL 去重为 236 条，出现在 133 个仓库。跨 fork 的同一个 SHA 不算独立行为证据 |
| GitHub 全站代码检索 2 组 | 无法取回 | 两次匿名 API 均为 HTTP 401。随后查公开源码、目录树、提交差异和网页索引。没有请求登录 |
| 议题、提交、贡献者与技术对照补充 | 130 个新增地址 | 议题和提交共涉及 221 个仓库。扣掉已经出现的，再沿贡献者和引用补入相关项目，包含待确认和误命中项 |
| 历史索引和补查 | 43 个新增地址 | 早期索引 361 个地址中 328 个已独立命中，另补 33 个。再补 10 个网页、助手与组件参照 |
| **合并台账** | **1,697 个唯一地址** | 1,524 + 130 + 43，按 owner/repo 忽略大小写。此数包含排除项与分支，不能当成适配数量 |

**覆盖深度。** 先查名称、简介和 README，再查 Issues、PR、提交与分支。Q01 单查 RC003 取 3 页，Q10 专查 fork 取 7 页。匿名返回的每页最多 100 条。Q24、Q46、Q50、Q59、Q62、Q65 各比接口报告总数少 1 条，改为按更新时间排序后仍然存在，未将空缺当作已取回。Q42 原本标记结果不完整，按提交日期重查后得到相同的 45 个地址且完整标记恢复。复查请求不重复计数。各次检索可能受索引、权限、时间和分页变化影响。未覆盖私有仓库、全站未索引代码、所有非默认分支、全部历史讨论及仅在其他平台维护的版本。

**保留和排除。** 以项目名、说明、平台、实际控制方向分组。取得 1,590 份说明文件，按读取文本的 SHA-256 分为 1,000 种内容。批量关键词初筛和重点逐页阅读分开。两份 README 相同不能证明代码完全相同，内容有差别也不证明功能增加。1,697 个地址中，126 个明确把 2 Pro 或 RC003 放进桌面端工作流，包含组合方案、插件和实验项目。另有 46 个型号或实现待核、26 个预设或串接、44 个其他平台或硬件桥、78 个其他型号或外设、61 个通用技术或流程。分支中 4 个核过差异，819 个未逐一比代码。另有 24 个待查，235 个电视等反向控制，189 个同名或无关，45 个目录或间接提及。

**具体查法。** 查询记录逐行保留 65 条 API 查询、返回总数、实际取得量和页数。中文种子涵盖“小米遥控器”“小米蓝牙语音遥控器”“小米遥控器 2 Pro”等，英文及别名涵盖 RC003、RC003-MS、MI-RC003、MI RC、RC001、Xiaomi remote、Mi TV remote 等。与 Windows、macOS、Bluetooth、BLE、HID、ATVV、2717/32B8、麦克风、语音解码、键位映射、Agent、远程控制、UU、双机和各助手名交叉。网页搜索还使用过以下组合，未把搜索引擎的估算命中数加入上表。

- “site:github.com RC003 小米 蓝牙遥控器 2 Pro Mac 麦克风 Windows Xiaomi Remote HID Agent”
- “site:github.com MI-RC003 macOS 语音 小米遥控器 Windows 2 pro”
- “site:github.com Xiaomi RC003 Bluetooth remote voice HID audio”
- “site:github.com RC003 安全启动 三键 长按 麦克风 丢字 误触 系统”
- “site:github.com AB5E0001 6E400001 RC003 Xiaomi ATVV HOGP”
- “site:github.com UU remote microphone RC003-Ms tablet mac voice Typeless virtual mic”

**独立搜索的增量。** 在上述 126 个桌面候选中，122 个地址也在早期索引。新找到的四个地址各有不同价值。[MicFlurry](https://github.com/phateffect/mic-flurry) 涉及额外权限的独占组件，[dsh-stt-hant](https://github.com/itdogwowo/dsh-stt-hant) 区分应用内与系统范围触发，[remote-focus](https://github.com/seanforge/remote-focus) 在既有映射器上做桌面焦点导航。[Axonkey 当前仓库](https://github.com/leowzz/axonkey)和早期索引的 [1504503553 分支](https://github.com/1504503553/axonkey)分别对应两个地址，不能照搬旧分支的驱动结论。这四项是地址增量，不能推断有四个独立新产品。

**引用和衍生项目。** 查看过 SayAll Windows、Remote Buddy Windows、OpenRemoteAssistant 的公开分支、贡献者和 fork 列表，沿 qeeing、zfdang、ru-gong、Felix93332 和 kxn 的公开项目继续找。分支名如冷启动首按、F5 抑制只作追查线索。还查阅了[重复确认讨论](https://github.com/GetSayAll/remote-mic-app-windows/discussions/539)等记录，没有采纳作者或用户尚未证实的因果解释。具体差异如下。

| 分支与上游比较 | 观测 | 使用方式 |
|---|---|---|
| [WShawnMing/sayall-qianwen](https://github.com/HD838A/remote-mic-app/compare/main...WShawnMing:codex/qianwen-remote) | 比较时有 2 个分支独有提交，涉及千问快捷操作、指引与代码 | 验证按目标软件配置的必要性 |
| [AmiyaVince/MoteDeck](https://github.com/HZDavy/MoteDeck/compare/main...AmiyaVince:main) | 4 个分支独有提交，涉及便携数据和配置位置 | 看迁移与卸载对用户数据的影响 |
| [letjar/windows-remote-mic-app](https://github.com/ZSTDJan/windows-remote-mic-app/compare/main...letjar:main) | 3 个分支独有提交，当前差异仅见 README | 不把分支宣传计作代码支持 |
| [WuYuStar/vibenano](https://github.com/ZSTDJan/windows-remote-mic-app/compare/main...WuYuStar:codex/vibenano-1.0.107) | 10 个独有提交，多个实际文件有变更，比较接口已返回 300 个文件 | 保留为衍生线索，未确认全部差异及硬件表现 |

## 三、哪些部分有较好的参照

| 对应需求 | 较充分的参考 | 仍要补的证据 |
|---|---|---|
| A、B、H01、H02 | 逐设备输入、按应用配置和手势，R01、R02、R05、R12、R16 | 同型号不同固件，每键的原生副作用，休眠、并发键盘和崩溃时的恢复 |
| C、D、I05 至 I09 | 语音通知、ADPCM、虚拟输出、本地识别和输入法触发，R03、R04、R11、R15、R24 | 从按住开始到目标真正收音、草稿保真、编辑后撤回、费用及隐私。没有统一的外部完成回执 |
| E、I10 | 结构化助手、待办与界面辅助，R08、R14、R18、R19、R23、R26 | 同一宿主实例、请求时效、已答与已失效、两机同时操作。只有窗口时禁止代批 |
| F、I01 至 I04 | 独立传音、局域网文字及远端路由，R06、R07、R09、R20 | 两端蓝牙直连、正常 UU 键鼠并存、两个方向防重复和恢复原音源仍需组合验证 |
| G、H03 至 H06 | 外设导入、输入恢复和故障处理，R05、R13、R22、R25、R26 | 不改用户设置的回滚、敏感历史、系统原键不受控时的锁定范围和非抢焦提示 |

## 四、26 个重点项目的能力与限制

按对轻遥决策的参考优先级排列。前九项优先排除设备、双机和任务定向风险。表内是发表者的范围说明和公开代码可见的路径，不代表这些版本在目标电脑上通过。

| 次序 | 项目与平台 | 输入 | 声音 | 输出 | 助手或双机 | 重要限制与取舍 |
|---|---|---|---|---|---|---|
| R01 | [zfdang/remote-buddy-windows](https://github.com/zfdang/remote-buddy-windows)<br>Windows | 原生直通 | ATVV | 桌面动作 | 无定向证据 | Windows 先验证哪几个键只能直通。管理权限和额外追踪不能默认启用。 |
| R02 | [HD838A/remote-mic-app](https://github.com/HD838A/remote-mic-app)<br>Mac | 设备监听与独占尝试 | ATVV 与虚拟输入 | 输入法 | 无定向证据 | 验证唤醒后的第一次输入，把“看到键”和“可说话”分开。发布版与主分支要各测。 |
| R03 | [ru-gong/OpenRemoteAssistant](https://github.com/ru-gong/OpenRemoteAssistant)<br>Mac、Windows | 专用 HID 与钩子 | ATVV | 专用虚拟输入或 VB-CABLE | 快捷触发 | 适合查固件误拒与键盘混用。Windows 10 有作者记录，不能外推到 11。 |
| R04 | [GetSayAll/remote-mic-app-windows](https://github.com/GetSayAll/remote-mic-app-windows)<br>Windows | Raw Input 与补采 | ATVV 与电量 | 音频桥 | 无定向证据 | 区分蓝牙数据、输出设备和输入法停录。额外权限及系统级组件单独审。 |
| R05 | [godarrenw/mi_remote_control](https://github.com/godarrenw/mi_remote_control)<br>Mac | 13 键与动作层 | ATVV | 输入法和桌面动作 | 有 Hooks，非通用审批 | 看单手操作与切窗恢复。不能照搬固定空键、组合键或一键批准。 |
| R06 | [ru-gong/tablet-remote-voice](https://github.com/ru-gong/tablet-remote-voice)<br>Android 到 Mac | 含确认转发 | 独立传音 | 定向虚拟设备 | 输入法快捷触发 | 最接近远端原声场景。发送端是 Android，不能证明 Windows 到 Mac 已通过。 |
| R07 | [kxn/remote-voice-input](https://github.com/kxn/remote-voice-input)<br>Windows 到 Windows | USB 桥 | 桥接音源 | 局域网文字与按键 | 非 UU | 可借鉴失焦暂存。原方案面向 USB 桥、mstsc 和明文局域网传输，不适合直接采用。 |
| R08 | [zexuanw958-svg/agent-remote](https://github.com/zexuanw958-svg/agent-remote)<br>Mac | HID | ATVV 与本地识别 | 预览 | Codex 协议 | 最直接的助手对照。作者仍列真实投递与审批待验，轻遥不能让同一确认键同时承担导航和授权。 |
| R09 | [CapriceStarStudio/SayWarp](https://github.com/CapriceStarStudio/SayWarp)<br>Mac、Windows | 外部触发 | 无内麦证据 | 双向文字 | 非助手协议 | 参考双机提示和角色选择。粘贴与前台判断无法保证应用收妥或每个控件可撤回。 |
| R10 | [zfdang/remote-buddy](https://github.com/zfdang/remote-buddy)<br>Mac | 按应用键位 | ATVV 与电量 | 虚拟麦克风 | 应用级 | 参考按应用配置和故障提示。停录修复对应的是 T1，不能当作 RC003 已修复。 |
| R11 | [HZDavy/MoteDeck](https://github.com/HZDavy/MoteDeck)<br>Windows | 多手势 | ATVV 与电量 | 离线或输入法 | 快捷触发 | 可借鉴有限的设置页和释放逻辑。额外驱动、模型和打包成本需拆算。 |
| R12 | [kuaner/rckeys](https://github.com/kuaner/rckeys)<br>Mac | 13 键研究 | 无内麦证据 | 按键映射 | 无定向证据 | 把同按依赖改为顺序操作。仅一个环境的证据，系统映射的生命周期仍需实测。 |
| R13 | [leowzz/axonkey](https://github.com/leowzz/axonkey)<br>Mac、Windows | Windows 专有输入驱动 | 设备桥 | 专有虚拟输入 | 提示词与命令 | 不能按较老的 Interception 说明推断当前版。必须独立验收驱动签名、兼容与卸载。 |
| R14 | [zmyisme/dsh-xiaomi-remote-2-pro](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro)<br>Windows、DSH | 页面键盘事件 | 系统默认麦 | 宿主草稿 | DSH 专用 | 遥控器触发与遥控器内麦是两件事。控件正在编辑时有按键被跳过的报告。 |
| R15 | [nijez/open-voice-bridge](https://github.com/nijez/open-voice-bridge)<br>Mac、Windows 候选 | 按键映射 | ATVV | BlackHole | 快捷触发 | 适合研究小型工具与重连。公开主线较早，需复核耳机热插拔后的路由。 |
| R16 | [ZSTDJan/windows-remote-mic-app](https://github.com/ZSTDJan/windows-remote-mic-app)<br>Windows | 单击双击长按 | ATVV | 转写软件 | 应用命令 | 参考按键状态与排错。清理修正涉及其他型号，下载版的行为需另证。 |
| R17 | [fanxeon/mi-ao](https://github.com/fanxeon/mi-ao)<br>Mac | HID | ATVV 与本地识别 | 前台输入 | 应用级 Codex | “当前 Codex 任务”不能代替经过核验的会话 ID。用噪声误识别样例做负测。 |
| R18 | [tokenzz-vip/RcHarness](https://github.com/tokenzz-vip/RcHarness)<br>Mac | HID | 断流超时保护 | 常用语与快捷键 | 应用级 | 可借鉴收音异常提示。列出 OpenCode、Claude 等应用并不证明能答复它们的权限请求。 |
| R19 | [dqrcsc/one-more-step](https://github.com/dqrcsc/one-more-step)<br>Mac、移动端 | 手机主控 | 非本轮链路 | 跨端任务 | 多助手入口 | 路径、私有数据和桌面入口变化成本高。研究状态与控制分层，不读取用户历史库。 |
| R20 | [suuyiiiiii-droid/orvio](https://github.com/suuyiiiiii-droid/orvio)<br>Mac、Windows | 模式键 | 各设备不同 | 显示器输入源 | 非会话定向 | 不能由切屏推导跨机动作已送达。对显示端切换和控制目标分开命名。 |
| R21 | [2655ai/remote-bridge-hub](https://github.com/2655ai/remote-bridge-hub)<br>Windows | 按键桥 | ATVV 解码 | 录音路径 | 无定向证据 | 适合辨别协议分歧。公开发行较早，后续文档及代码变化不能当已发布版本。 |
| R22 | [Sorasukiawa/VoxPalm](https://github.com/Sorasukiawa/VoxPalm)<br>Mac | 其他外设 | 小米计划中 | 离线管理 | 非会话定向 | README 将小米 2 与 2 Pro 列为计划中。可比较离线管理，不能用作 RC003 支持证据。 |
| R23 | [Samuel5945/AgentRMC](https://github.com/Samuel5945/AgentRMC)<br>Windows | 多类设备 | 含语音 | 应用联动 | 待办与回执 | 参考待办入口。RC003 解码接入仍列为待办，不能认定这只遥控器已收音。 |
| R24 | [realDGD/VoiRemote](https://github.com/realDGD/VoiRemote)<br>Mac | HID | ATVV | 输入法与时限提醒 | 未证实 | 固定时长和窗口外形针对特定版本。只在实测过这一批设备后才显示倒计时。 |
| R25 | [jinsihou19/codex-wand](https://github.com/jinsihou19/codex-wand)<br>Mac | 按键与手势 | ATVV 和电脑麦 | 虚拟输入 | Codex 键位 | 适合核对双麦竞争。Codex 快捷键能否改动目标取决于前台，不能代表会话协议。 |
| R26 | [szhjia/infinite-remote-app](https://github.com/szhjia/infinite-remote-app)<br>Mac | 设备包 | 语音入口 | 配置导入 | 辅助功能识别 | 参考一次性确认与导入预检。通过按钮文字判断审批易受本地化和版本影响。 |

## 五、版本、关键文件和近期反馈

“分支快照”给出检索当日的版本。“相关提交”选近期影响功能、配置或交互的一次修订，可能早于最新的文档、发布、合并或其他型号提交。日期按公开记录。发行版未必包含当前分支改动。17 个仓库查询了 API 的提交、Release、议题及 PR，另 9 个通过 GitHub 的提交、发行、开放与已关闭列表交叉查验。部分 API 列表仅取近期 25 个提交、5 个发行、100 个议题与 PR 混合项、30 个 PR。“未见”仅限本次公开页面或查询窗口。标成“已合并”不意味着已发布、已复测或已经解决所有硬件环境的问题。

### R01　[zfdang/remote-buddy-windows](https://github.com/zfdang/remote-buddy-windows)

按来源收普通键，方向和确认有原生动作。作者称额外追踪可补返回与音量。

- 分支快照 [main · d997f49afa](https://github.com/zfdang/remote-buddy-windows/tree/d997f49afaf2b7d0ce944a750b37ab4202e8e3cb)（2026-12-19）。相关提交 [d997f49afa · 重连降频](https://github.com/zfdang/remote-buddy-windows/commit/d997f49afaf2b7d0ce944a750b37ab4202e8e3cb)（2026-12-19）。
- [发行记录 · v26-12-19.386](https://github.com/zfdang/remote-buddy-windows/releases/tag/v26-12-19.386)，许可标记 [GPL-3.0](https://github.com/zfdang/remote-buddy-windows/blob/d997f49afaf2b7d0ce944a750b37ab4202e8e3cb/LICENSE)。
- 文件 [src/RemoteBuddy.Core/Remotes/Xiaomi/XiaomiRemoteDefinition.cs](https://github.com/zfdang/remote-buddy-windows/blob/d997f49afaf2b7d0ce944a750b37ab4202e8e3cb/src/RemoteBuddy.Core/Remotes/Xiaomi/XiaomiRemoteDefinition.cs)、[src/RemoteBuddy.Platform.Windows/Input/RawInputReceiver.cs](https://github.com/zfdang/remote-buddy-windows/blob/d997f49afaf2b7d0ce944a750b37ab4202e8e3cb/src/RemoteBuddy.Platform.Windows/Input/RawInputReceiver.cs)。
- [议题 161 · 前台应用未正确聚焦](https://github.com/zfdang/remote-buddy-windows/issues/161)。[PR 175 · 合并重连退避，案例为其他遥控器](https://github.com/zfdang/remote-buddy-windows/pull/175)。

### R02　[HD838A/remote-mic-app](https://github.com/HD838A/remote-mic-app)

独占失败可转监听，电量与音频另管。近期报告有休眠后首按只重连。

- 分支快照 [main · 8ac4e6a4b2](https://github.com/HD838A/remote-mic-app/tree/8ac4e6a4b21660132b77dae69a422d6ee8378e75)（2026-12-18）。相关提交 [06e533b729 · 软件语音键提交窗口](https://github.com/HD838A/remote-mic-app/commit/06e533b7291d3718987b2d4acff8ad9a81f27f3e)（2026-12-18）。
- [发行记录 · v2.0.23 预发布，另见 v2.0.22](https://github.com/HD838A/remote-mic-app/releases)，许可标记 [GPL-3.0](https://github.com/HD838A/remote-mic-app/blob/8ac4e6a4b21660132b77dae69a422d6ee8378e75/LICENSE.md)。
- 文件 [Sources/RemoteMic/HIDRemoteMonitor.swift](https://github.com/HD838A/remote-mic-app/blob/8ac4e6a4b21660132b77dae69a422d6ee8378e75/Sources/RemoteMic/HIDRemoteMonitor.swift)、[Sources/RemoteMic/XiaomiBluetoothBridge.swift](https://github.com/HD838A/remote-mic-app/blob/8ac4e6a4b21660132b77dae69a422d6ee8378e75/Sources/RemoteMic/XiaomiBluetoothBridge.swift)。
- [议题 1311 · 首按只重连，已关闭](https://github.com/HD838A/remote-mic-app/issues/1311)。[PR 1396 · 已合并输入源恢复时机修正](https://github.com/HD838A/remote-mic-app/pull/1396)。

### R03　[ru-gong/OpenRemoteAssistant](https://github.com/ru-gong/OpenRemoteAssistant)

严格核验设备身份，Windows 端明确承认低级钩子没有可靠来源。

- 分支快照 [main · 6fd396b651](https://github.com/ru-gong/OpenRemoteAssistant/tree/6fd396b651355df6622c06c1f11c46a18666d889)（2026-09-21）。相关提交 [6fd396b651 · Windows 音频诊断预览](https://github.com/ru-gong/OpenRemoteAssistant/commit/6fd396b651355df6622c06c1f11c46a18666d889)（2026-09-21）。
- [发行记录 · v0.3.1-win 预发布，Mac v0.2.10 预发布](https://github.com/ru-gong/OpenRemoteAssistant/releases)，许可标记 [GPL-3.0-only](https://github.com/ru-gong/OpenRemoteAssistant/blob/6fd396b651355df6622c06c1f11c46a18666d889/LICENSE)。
- 文件 [apps/macos/Sources/DeviceProfile.swift](https://github.com/ru-gong/OpenRemoteAssistant/blob/6fd396b651355df6622c06c1f11c46a18666d889/apps/macos/Sources/DeviceProfile.swift)、[apps/windows/src/OpenRemoteAssistant.Win/HidBridge.cs](https://github.com/ru-gong/OpenRemoteAssistant/blob/6fd396b651355df6622c06c1f11c46a18666d889/apps/windows/src/OpenRemoteAssistant.Win/HidBridge.cs)。
- [议题 1 · 软件 A.7.0.7 绑定和长段收音报告](https://github.com/ru-gong/OpenRemoteAssistant/issues/1)。[未见 PR](https://github.com/ru-gong/OpenRemoteAssistant/pulls)。

### R04　[GetSayAll/remote-mic-app-windows](https://github.com/GetSayAll/remote-mic-app-windows)

WinRT 电量、起流、特殊键补采均有代码。用户报告长按期间输入法提前停止。

- 分支快照 [main · 8466e45da8](https://github.com/GetSayAll/remote-mic-app-windows/tree/8466e45da8634c2104da1ca0aa85ef4d3c41d40a)（2026-12-18）。相关提交 [32ba16903a · 高权限前台的输入处理](https://github.com/GetSayAll/remote-mic-app-windows/commit/32ba16903af237f5ba4a21260765ea9f19c9fc56)（2026-12-17）。
- [发行记录 · v1.9.95](https://github.com/GetSayAll/remote-mic-app-windows/releases/tag/v1.9.95)，许可标记 [GPL-3.0](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/LICENSE)。
- 文件 [crates/sayall-windows/src/ble.rs](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/crates/sayall-windows/src/ble.rs)、[crates/sayall-windows/src/bthport_etw.rs](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/crates/sayall-windows/src/bthport_etw.rs)。
- [议题 592 · RC003 长按中断，仍开放](https://github.com/GetSayAll/remote-mic-app-windows/issues/592)。[PR 578 · 已合并补采失败后的原生键恢复](https://github.com/GetSayAll/remote-mic-app-windows/pull/578)。

### R05　[godarrenw/mi_remote_control](https://github.com/godarrenw/mi_remote_control)

把按键、按应用操作层、音频和语音手势拆开。源码有录音时限和状态处理。

- 分支快照 [main · e163ab0483](https://github.com/godarrenw/mi_remote_control/tree/e163ab04836034f20b00bf9087f8931e804aa0c6)（2026-12-09）。相关提交 [e163ab0483 · 点击语音与输入恢复](https://github.com/godarrenw/mi_remote_control/commit/e163ab04836034f20b00bf9087f8931e804aa0c6)（2026-12-09）。
- [发行记录 · v0.2.0](https://github.com/godarrenw/mi_remote_control/releases/tag/v0.2.0)，许可标记 [MIT](https://github.com/godarrenw/mi_remote_control/blob/e163ab04836034f20b00bf9087f8931e804aa0c6/LICENSE)。
- 文件 [Sources/MiRemote/HID/HIDEngine.swift](https://github.com/godarrenw/mi_remote_control/blob/e163ab04836034f20b00bf9087f8931e804aa0c6/Sources/MiRemote/HID/HIDEngine.swift)、[Sources/MiRemote/Actions/VoiceTrigger.swift](https://github.com/godarrenw/mi_remote_control/blob/e163ab04836034f20b00bf9087f8931e804aa0c6/Sources/MiRemote/Actions/VoiceTrigger.swift)。
- [议题 27 · 有多项人工验证待做](https://github.com/godarrenw/mi_remote_control/issues/27)。[PR 25 · 已合并跨应用语音修复](https://github.com/godarrenw/mi_remote_control/pull/25)。

### R06　[ru-gong/tablet-remote-voice](https://github.com/ru-gong/tablet-remote-voice)

明确把 UU 画面和独立语音中继分开。接收端写指定虚拟输出，另发软件热键。

- 分支快照 [main · 2b87056d22](https://github.com/ru-gong/tablet-remote-voice/tree/2b87056d225596dc13821555dde0d00f126199db)（2026-12-08）。相关提交 [2b87056d22 · 平板端 0.1.11](https://github.com/ru-gong/tablet-remote-voice/commit/2b87056d225596dc13821555dde0d00f126199db)（2026-12-08）。
- [发行记录 · 未见 Release](https://github.com/ru-gong/tablet-remote-voice/releases)，许可标记 [GPL-3.0-only](https://github.com/ru-gong/tablet-remote-voice/blob/2b87056d225596dc13821555dde0d00f126199db/LICENSE)。
- 文件 [mac/Sources/TabletVoiceMac/Audio.swift](https://github.com/ru-gong/tablet-remote-voice/blob/2b87056d225596dc13821555dde0d00f126199db/mac/Sources/TabletVoiceMac/Audio.swift)、[mac/Sources/TabletVoiceCore/Session.swift](https://github.com/ru-gong/tablet-remote-voice/blob/2b87056d225596dc13821555dde0d00f126199db/mac/Sources/TabletVoiceCore/Session.swift)。
- [未见议题](https://github.com/ru-gong/tablet-remote-voice/issues)。[未见 PR](https://github.com/ru-gong/tablet-remote-voice/pulls)。

### R07　[kxn/remote-voice-input](https://github.com/kxn/remote-voice-input)

按下时记录路由，目标过期不随意改投，协议区分焦点和修订。

- 分支快照 [main · 8a13ae0c43](https://github.com/kxn/remote-voice-input/tree/8a13ae0c436583534eeb74e1a912a1cf1ad73458)（2026-09-16）。相关提交 [8a13ae0c43 · 配对占用保护](https://github.com/kxn/remote-voice-input/commit/8a13ae0c436583534eeb74e1a912a1cf1ad73458)（2026-09-16）。
- [发行记录 · 未见 Release](https://github.com/kxn/remote-voice-input/releases)，许可标记 [MIT](https://github.com/kxn/remote-voice-input/blob/8a13ae0c436583534eeb74e1a912a1cf1ad73458/LICENSE)。
- 文件 [native/src/MiRemote.Core/Lan/InteractionRouter.cs](https://github.com/kxn/remote-voice-input/blob/8a13ae0c436583534eeb74e1a912a1cf1ad73458/native/src/MiRemote.Core/Lan/InteractionRouter.cs)、[docs/lan-agent-protocol.md](https://github.com/kxn/remote-voice-input/blob/8a13ae0c436583534eeb74e1a912a1cf1ad73458/docs/lan-agent-protocol.md)。
- [未见议题](https://github.com/kxn/remote-voice-input/issues)。[未见 PR](https://github.com/kxn/remote-voice-input/pulls)。

### R08　[zexuanw958-svg/agent-remote](https://github.com/zexuanw958-svg/agent-remote)

已有 Codex 线程、审批请求与中断的客户端代码，有口述预览。

- 分支快照 [main · d032f43ecc](https://github.com/zexuanw958-svg/agent-remote/tree/d032f43ecc8aca4f352d78c86f87c64f1fe0ad66)（2026-09-03）。相关提交 [cb42be6ee8 · 收紧实体语音触发条件](https://github.com/zexuanw958-svg/agent-remote/commit/cb42be6ee8b00a9a6aa109149cdb7714a680fdf8)（2026-09-01）。
- [发行记录 · 未见 Release](https://github.com/zexuanw958-svg/agent-remote/releases)，许可标记 [MIT](https://github.com/zexuanw958-svg/agent-remote/blob/d032f43ecc8aca4f352d78c86f87c64f1fe0ad66/LICENSE)。
- 文件 [Sources/AgentRemoteCore/CodexAppServerClient.swift](https://github.com/zexuanw958-svg/agent-remote/blob/d032f43ecc8aca4f352d78c86f87c64f1fe0ad66/Sources/AgentRemoteCore/CodexAppServerClient.swift)、[Sources/AgentRemoteCore/AgentStateMachine.swift](https://github.com/zexuanw958-svg/agent-remote/blob/d032f43ecc8aca4f352d78c86f87c64f1fe0ad66/Sources/AgentRemoteCore/AgentStateMachine.swift)。
- [未见议题](https://github.com/zexuanw958-svg/agent-remote/issues)。[未见 PR](https://github.com/zexuanw958-svg/agent-remote/pulls)。

### R09　[CapriceStarStudio/SayWarp](https://github.com/CapriceStarStudio/SayWarp)

将已有语音输入的文字交给另一台机器。关注焦点、剪贴板和两端版本兼容。

- 分支快照 [main · 131b95f681](https://github.com/CapriceStarStudio/SayWarp/tree/131b95f68135b9f85ee4985e4b5a7258946c70ca)（2026-12-10）。相关提交 [287f3e797d · 握手并发与超时](https://github.com/CapriceStarStudio/SayWarp/commit/287f3e797d14b87fa3912bd36daa92025a1d24eb)（2026-12-03）。
- [发行记录 · v0.1.3](https://github.com/CapriceStarStudio/SayWarp/releases)，许可标记 [MIT](https://github.com/CapriceStarStudio/SayWarp/blob/131b95f68135b9f85ee4985e4b5a7258946c70ca/LICENSE)。
- 文件 [mac/Sources/FocusMonitor.swift](https://github.com/CapriceStarStudio/SayWarp/blob/131b95f68135b9f85ee4985e4b5a7258946c70ca/mac/Sources/FocusMonitor.swift)、[mac/Sources/PasteHelper.swift](https://github.com/CapriceStarStudio/SayWarp/blob/131b95f68135b9f85ee4985e4b5a7258946c70ca/mac/Sources/PasteHelper.swift)。
- [未见议题](https://github.com/CapriceStarStudio/SayWarp/issues)。[未见 PR](https://github.com/CapriceStarStudio/SayWarp/pulls)。

### R10　[zfdang/remote-buddy](https://github.com/zfdang/remote-buddy)

电量、断流与录音结束分开管理。有 RC003 配合豆包的用户经验。

- 分支快照 [main · 6d02e4c3c7](https://github.com/zfdang/remote-buddy/tree/6d02e4c3c7dfd94e4468b9451de10dde12d0c662)（2026-12-19）。相关提交 [6d02e4c3c7 · 停录期间的提前清理](https://github.com/zfdang/remote-buddy/commit/6d02e4c3c7dfd94e4468b9451de10dde12d0c662)（2026-12-19）。
- [发行记录 · v26-12-19.1193](https://github.com/zfdang/remote-buddy/releases/tag/v26-12-19.1193)，许可标记 [GPL-3.0](https://github.com/zfdang/remote-buddy/blob/6d02e4c3c7dfd94e4468b9451de10dde12d0c662/LICENSE)。
- 文件 [Sources/RemoteBuddy/Devices/BluetoothRemoteBridge.VoiceSession.swift](https://github.com/zfdang/remote-buddy/blob/6d02e4c3c7dfd94e4468b9451de10dde12d0c662/Sources/RemoteBuddy/Devices/BluetoothRemoteBridge.VoiceSession.swift)、[Sources/RemoteBuddy/Devices/BluetoothRemoteBridge.Battery.swift](https://github.com/zfdang/remote-buddy/blob/6d02e4c3c7dfd94e4468b9451de10dde12d0c662/Sources/RemoteBuddy/Devices/BluetoothRemoteBridge.Battery.swift)。
- [议题 487 · RC003 分应用设置和自动发送诉求](https://github.com/zfdang/remote-buddy/issues/487)。[PR 490 · 合并 T1 停录相关修复](https://github.com/zfdang/remote-buddy/pull/490)。

### R11　[HZDavy/MoteDeck](https://github.com/HZDavy/MoteDeck)

协议、设备和语音分区，提供虚拟输出与本地 SenseVoice 等不同入口。

- 分支快照 [main · 55d2a75ff7](https://github.com/HZDavy/MoteDeck/tree/55d2a75ff78506ad6179c7fa7070efc9e038515b)（2026-12-11）。相关提交 [3b4807e508 · 防止迟到控制事件留下按住状态](https://github.com/HZDavy/MoteDeck/commit/3b4807e5082acae6aa1207602c9b3eb66a7c86d0)（2026-12-10）。
- [发行记录 · v0.4.7](https://github.com/HZDavy/MoteDeck/releases/tag/v0.4.7)，许可标记 [GPL-3.0](https://github.com/HZDavy/MoteDeck/blob/55d2a75ff78506ad6179c7fa7070efc9e038515b/LICENSE.md)。
- 文件 [apps/windows/motedeck/src/motedeck/atvv_protocol.py](https://github.com/HZDavy/MoteDeck/blob/55d2a75ff78506ad6179c7fa7070efc9e038515b/apps/windows/motedeck/src/motedeck/atvv_protocol.py)、[apps/windows/motedeck/src/motedeck/battery_monitor_winrt.py](https://github.com/HZDavy/MoteDeck/blob/55d2a75ff78506ad6179c7fa7070efc9e038515b/apps/windows/motedeck/src/motedeck/battery_monitor_winrt.py)。
- [议题 106 · 有软件无法被语音键唤醒](https://github.com/HZDavy/MoteDeck/issues/106)。[PR 116 · 已合并迟到控制事件处理](https://github.com/HZDavy/MoteDeck/pull/116)。

### R12　[kuaner/rckeys](https://github.com/kuaner/rckeys)

报告同一固件下独占被拒、若干按键不能同时上报，采用限设备的原键处理。

- 分支快照 [main · 3b7c2aa3ef](https://github.com/kuaner/rckeys/tree/3b7c2aa3ef96cf8caec9a677aaab08ad2de820bf)（2026-08-21）。相关提交 [93f5596050 · 设置窗口位置](https://github.com/kuaner/rckeys/commit/93f55960500d875a42c0f16950359be3e390f5aa)（2026-08-21）。
- [发行记录 · v0.3.3](https://github.com/kuaner/rckeys/releases/tag/v0.3.3)，许可标记 [MIT](https://github.com/kuaner/rckeys/blob/3b7c2aa3ef96cf8caec9a677aaab08ad2de820bf/LICENSE)。
- 文件 [Sources/RCKeys/Remap.swift](https://github.com/kuaner/rckeys/blob/3b7c2aa3ef96cf8caec9a677aaab08ad2de820bf/Sources/RCKeys/Remap.swift)、[Sources/RCKeys/HID.swift](https://github.com/kuaner/rckeys/blob/3b7c2aa3ef96cf8caec9a677aaab08ad2de820bf/Sources/RCKeys/HID.swift)。
- [未见议题](https://github.com/kuaner/rckeys/issues)。[未见 PR](https://github.com/kuaner/rckeys/pulls)。

### R13　[leowzz/axonkey](https://github.com/leowzz/axonkey)

跨平台设置、设备学习和专有键盘驱动。Windows 还使用单独的虚拟音频驱动。

- 分支快照 [main · b963eb7a27](https://github.com/leowzz/axonkey/tree/b963eb7a2749b8a92f4dc666380d0d5b62ca5ec9)（2026-12-17）。相关提交 [7f95c0baf8 · 高不透明度界面调整](https://github.com/leowzz/axonkey/commit/7f95c0baf86dcfcb44b1f6c598e512cf15dc1789)（2026-12-17）。
- [发行记录 · v1.10.6](https://github.com/leowzz/axonkey/releases/tag/v1.10.6)，许可标记 [GPL-3.0-only 附例外](https://github.com/leowzz/axonkey/blob/b963eb7a2749b8a92f4dc666380d0d5b62ca5ec9/LICENSE)。
- 文件 [src-tauri/src/input_service/windows_quarbor.rs](https://github.com/leowzz/axonkey/blob/b963eb7a2749b8a92f4dc666380d0d5b62ca5ec9/src-tauri/src/input_service/windows_quarbor.rs)、[docs/quarbor-v3-read.md](https://github.com/leowzz/axonkey/blob/b963eb7a2749b8a92f4dc666380d0d5b62ca5ec9/docs/quarbor-v3-read.md)。
- [议题 121 · RC003 断连及专有驱动启动失败](https://github.com/leowzz/axonkey/issues/121)。[PR 123 · 已合并外观修订](https://github.com/leowzz/axonkey/pull/123)。

### R14　[zmyisme/dsh-xiaomi-remote-2-pro](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro)

宿主内识别 F5、调录音、改草稿。资料明确使用系统默认麦克风。

- 分支快照 [main · 33f0b9e2d3](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/tree/33f0b9e2d39767bc92246cab80ae8d4b6fadf9c8)（2026-10-13）。相关提交 [eb5660943f · DSH 遥控器插件](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/commit/eb5660943f226edc3c9293b581dcb2314b1a8f85)（2026-10-13）。
- [发行记录 · 未见 Release](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/releases)，许可标记 [MIT](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/blob/33f0b9e2d39767bc92246cab80ae8d4b6fadf9c8/LICENSE)。
- 文件 [lib/keys.js](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/blob/33f0b9e2d39767bc92246cab80ae8d4b6fadf9c8/lib/keys.js)、[docs/ARCHITECTURE.md](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/blob/33f0b9e2d39767bc92246cab80ae8d4b6fadf9c8/docs/ARCHITECTURE.md)。
- [议题 1 · 输入框内 F5 被忽略](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/issues/1)。[未见 PR](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/pulls)。

### R15　[nijez/open-voice-bridge](https://github.com/nijez/open-voice-bridge)

原生菜单栏、13 键、按住说、BlackHole。作者区分 Mac 已测和 Windows 候选。

- 分支快照 [main · 1796b149f7](https://github.com/nijez/open-voice-bridge/tree/1796b149f752ff2d2fa82fd818f8a5a2bc60802a)（2026-07-30）。相关提交 [fb43c48f9b · 麦克风授权修复](https://github.com/nijez/open-voice-bridge/commit/fb43c48f9bd57919866d34194bb6d39e2d1005ba)（2026-07-29）。
- [发行记录 · v0.4.0](https://github.com/nijez/open-voice-bridge/releases/tag/v0.4.0)，许可标记 [GPL-3.0](https://github.com/nijez/open-voice-bridge/blob/1796b149f752ff2d2fa82fd818f8a5a2bc60802a/LICENSE)。
- 文件 [Sources/XiaomiRemoteBridgeMac/ATVVProtocol.swift](https://github.com/nijez/open-voice-bridge/blob/1796b149f752ff2d2fa82fd818f8a5a2bc60802a/Sources/XiaomiRemoteBridgeMac/ATVVProtocol.swift)、[Sources/XiaomiRemoteBridgeMac/HIDRemoteMonitor.swift](https://github.com/nijez/open-voice-bridge/blob/1796b149f752ff2d2fa82fd818f8a5a2bc60802a/Sources/XiaomiRemoteBridgeMac/HIDRemoteMonitor.swift)。
- [议题 6 · 断开耳机后无输出](https://github.com/nijez/open-voice-bridge/issues/6)。[PR 20 · 重建音频路径的 PR 未合并](https://github.com/nijez/open-voice-bridge/pull/20)。

### R16　[ZSTDJan/windows-remote-mic-app](https://github.com/ZSTDJan/windows-remote-mic-app)

手势判定区分立即动作和需要等待的二次触发，话筒键另行处理。

- 分支快照 [main · 03e19797ac](https://github.com/ZSTDJan/windows-remote-mic-app/tree/03e19797acc8f2aee032488ec13e5445d409d4ea)（2026-12-14）。相关提交 [97b594b6be · 修复设备释放异常后的清理](https://github.com/ZSTDJan/windows-remote-mic-app/commit/97b594b6bea6a1ef5ae5129f4cf63c32531660a4)（2026-11-02）。
- [发行记录 · v1.0.133](https://github.com/ZSTDJan/windows-remote-mic-app/releases/tag/v1.0.133)，许可标记 [GPL-3.0](https://github.com/ZSTDJan/windows-remote-mic-app/blob/03e19797acc8f2aee032488ec13e5445d409d4ea/LICENSE.md)。
- 文件 [apps/windows/rc003/src/ovb_rc003/button_gesture.py](https://github.com/ZSTDJan/windows-remote-mic-app/blob/03e19797acc8f2aee032488ec13e5445d409d4ea/apps/windows/rc003/src/ovb_rc003/button_gesture.py)、[apps/windows/rc003/src/ovb_rc003/atvv_session.py](https://github.com/ZSTDJan/windows-remote-mic-app/blob/03e19797acc8f2aee032488ec13e5445d409d4ea/apps/windows/rc003/src/ovb_rc003/atvv_session.py)。
- [议题 47 · 低级钩子失效的反馈](https://github.com/ZSTDJan/windows-remote-mic-app/issues/47)。[PR 48 · 豆包适配 PR 未合并](https://github.com/ZSTDJan/windows-remote-mic-app/pull/48)。

### R17　[fanxeon/mi-ao](https://github.com/fanxeon/mi-ao)

面向 Codex 的本地语音和按键。可见剪贴板、应用激活等交付逻辑。

- 分支快照 [main · d6019bcede](https://github.com/fanxeon/mi-ao/tree/d6019bcede80ff71d225385b5c44b6f5f84a4832)（2026-07-19）。相关提交 [0788c77203 · 最近非说明修订，提交摘要未细分](https://github.com/fanxeon/mi-ao/commit/0788c772033c72246e2181adadea72c61b05afd8)（2026-07-19）。
- [发行记录 · 未见 Release](https://github.com/fanxeon/mi-ao/releases)，许可标记 [MIT](https://github.com/fanxeon/mi-ao/blob/d6019bcede80ff71d225385b5c44b6f5f84a4832/LICENSE)。
- 文件 [Sources/MiAo/CodexSubmitter.swift](https://github.com/fanxeon/mi-ao/blob/d6019bcede80ff71d225385b5c44b6f5f84a4832/Sources/MiAo/CodexSubmitter.swift)、[Sources/MiAo/BLEVoiceBridge.swift](https://github.com/fanxeon/mi-ao/blob/d6019bcede80ff71d225385b5c44b6f5f84a4832/Sources/MiAo/BLEVoiceBridge.swift)。
- [议题 2 · 闲置后首段异常文本](https://github.com/fanxeon/mi-ao/issues/2)。[PR 3 · 解码同步修复尚未合并](https://github.com/fanxeon/mi-ao/pull/3)。

### R18　[tokenzz-vip/RcHarness](https://github.com/tokenzz-vip/RcHarness)

流内无数据的超时和整段上限分开，多个助手有应用级操作。

- 分支快照 [main · 1f3d68ca56](https://github.com/tokenzz-vip/RcHarness/tree/1f3d68ca5611db4bc02e7b0bb2a23e920450e57d)（2026-12-14）。相关提交 [1f3d68ca56 · 性能修订](https://github.com/tokenzz-vip/RcHarness/commit/1f3d68ca5611db4bc02e7b0bb2a23e920450e57d)（2026-12-14）。
- [发行记录 · v1.8.0](https://github.com/tokenzz-vip/RcHarness/releases)，许可标记 [GPL-3.0](https://github.com/tokenzz-vip/RcHarness/blob/1f3d68ca5611db4bc02e7b0bb2a23e920450e57d/LICENSE)。
- 文件 [Sources/RcHarness/RemoteVoiceStreamWatchdog.swift](https://github.com/tokenzz-vip/RcHarness/blob/1f3d68ca5611db4bc02e7b0bb2a23e920450e57d/Sources/RcHarness/RemoteVoiceStreamWatchdog.swift)、[Sources/RcHarness/XiaomiRemoteHID.swift](https://github.com/tokenzz-vip/RcHarness/blob/1f3d68ca5611db4bc02e7b0bb2a23e920450e57d/Sources/RcHarness/XiaomiRemoteHID.swift)。
- [议题 6 · 确认键意外打开音乐，已关](https://github.com/tokenzz-vip/RcHarness/issues/6)。[PR 4 · 已合并编辑器定位修复](https://github.com/tokenzz-vip/RcHarness/pull/4)。

### R19　[dqrcsc/one-more-step](https://github.com/dqrcsc/one-more-step)

能看到 Codex 队列和多个会话入口，属于多助手编排的旁证。

- 分支快照 [main · 9e4ee5f9fb](https://github.com/dqrcsc/one-more-step/tree/9e4ee5f9fbaa691e9d3c423b782180e88e6e63b2)（2026-12-18）。相关提交 [634a3ae309 · Mac 提示界面调整](https://github.com/dqrcsc/one-more-step/commit/634a3ae3097f0b587f09ccbe908f26f2a415ea9c)（2026-12-18）。
- [发行记录 · v4.9.0](https://github.com/dqrcsc/one-more-step/releases/tag/v4.9.0)，许可标记 [MIT](https://github.com/dqrcsc/one-more-step/blob/9e4ee5f9fbaa691e9d3c423b782180e88e6e63b2/LICENSE)。
- 文件 [mac-host/src/agent/agent-session-hub.ts](https://github.com/dqrcsc/one-more-step/blob/9e4ee5f9fbaa691e9d3c423b782180e88e6e63b2/mac-host/src/agent/agent-session-hub.ts)、[mac-host/src/transport/session-manager.ts](https://github.com/dqrcsc/one-more-step/blob/9e4ee5f9fbaa691e9d3c423b782180e88e6e63b2/mac-host/src/transport/session-manager.ts)。
- [未见议题](https://github.com/dqrcsc/one-more-step/issues)。[PR 2 · 已合并跨端附件处理，非遥控器验证](https://github.com/dqrcsc/one-more-step/pull/2)。

### R20　[suuyiiiiii-droid/orvio](https://github.com/suuyiiiiii-droid/orvio)

双机切换侧重显示器输入源和可选外设切换，键位按模式反馈。

- 分支快照 [main · 578b2c46b4](https://github.com/suuyiiiiii-droid/orvio/tree/578b2c46b441093af7f20a9fb9048ad19897e45d)（2026-11-26）。相关提交 [578b2c46b4 · 新增其他设备与静音路由调整](https://github.com/suuyiiiiii-droid/orvio/commit/578b2c46b441093af7f20a9fb9048ad19897e45d)（2026-11-26）。
- [发行记录 · v0.3.1-preview.20261127 预览](https://github.com/suuyiiiiii-droid/orvio/releases)，许可标记 [PolyForm Noncommercial 1.0.0](https://github.com/suuyiiiiii-droid/orvio/blob/578b2c46b441093af7f20a9fb9048ad19897e45d/LICENSE)。
- 文件 [macos/Sources/T1Platform/DisplaySwitch.swift](https://github.com/suuyiiiiii-droid/orvio/blob/578b2c46b441093af7f20a9fb9048ad19897e45d/macos/Sources/T1Platform/DisplaySwitch.swift)、[windows/T1Controller/DisplayService.cs](https://github.com/suuyiiiiii-droid/orvio/blob/578b2c46b441093af7f20a9fb9048ad19897e45d/windows/T1Controller/DisplayService.cs)。
- [未见议题](https://github.com/suuyiiiiii-droid/orvio/issues)。[未见 PR](https://github.com/suuyiiiiii-droid/orvio/pulls)。

### R21　[2655ai/remote-bridge-hub](https://github.com/2655ai/remote-bridge-hub)

入口小，能直接核对特征、通知和解码。旧组织链接会跳到现仓库。

- 分支快照 [main · 6c9e9f9e68](https://github.com/2655ai/remote-bridge-hub/tree/6c9e9f9e68a1f82b403f482625d96e4b4ef169b7)（2026-12-07）。相关提交 [76390501d2 · 校准小米按键界面](https://github.com/2655ai/remote-bridge-hub/commit/76390501d2082989f65e56de8ebb86d3c0ffa2a3)（2026-07-21）。
- [发行记录 · v1.0.0](https://github.com/2655ai/remote-bridge-hub/releases/tag/v1.0.0)，许可标记 [GPL-3.0](https://github.com/2655ai/remote-bridge-hub/blob/6c9e9f9e68a1f82b403f482625d96e4b4ef169b7/LICENSE)。
- 文件 [source/bridges/xiaomi/atvv_record.py](https://github.com/2655ai/remote-bridge-hub/blob/6c9e9f9e68a1f82b403f482625d96e4b4ef169b7/source/bridges/xiaomi/atvv_record.py)、[README.md](https://github.com/2655ai/remote-bridge-hub/blob/6c9e9f9e68a1f82b403f482625d96e4b4ef169b7/README.md)。
- [未见独立议题](https://github.com/2655ai/remote-bridge-hub/issues)。[PR 3 · 已合并小米桥接修复](https://github.com/2655ai/remote-bridge-hub/pull/3)。

### R22　[Sorasukiawa/VoxPalm](https://github.com/Sorasukiawa/VoxPalm)

有设备状态、模型管理与外部输入法的产品参考。

- 分支快照 [main · d523d0f957](https://github.com/Sorasukiawa/VoxPalm/tree/d523d0f957bec2a042d1998f4c3f1b08e951ac69)（2026-12-14）。相关提交 [ebebeeb198 · 模型下载与断点状态修订](https://github.com/Sorasukiawa/VoxPalm/commit/ebebeeb198cae7eef4281fc73df1b177e0cabce5)（2026-12-06）。
- [发行记录 · v0.1.0-beta.4 预发布](https://github.com/Sorasukiawa/VoxPalm/releases/tag/v0.1.0-beta.4)，许可标记 [GPL-3.0-only](https://github.com/Sorasukiawa/VoxPalm/blob/d523d0f957bec2a042d1998f4c3f1b08e951ac69/LICENSE)。
- 文件 [App/Sources/VoxPalm/WhisperModels.swift](https://github.com/Sorasukiawa/VoxPalm/blob/d523d0f957bec2a042d1998f4c3f1b08e951ac69/App/Sources/VoxPalm/WhisperModels.swift)、[Packages/VoxPalmCore/Sources/VoxPalmDevices/HIDMonitor.swift](https://github.com/Sorasukiawa/VoxPalm/blob/d523d0f957bec2a042d1998f4c3f1b08e951ac69/Packages/VoxPalmCore/Sources/VoxPalmDevices/HIDMonitor.swift)。
- [未见议题](https://github.com/Sorasukiawa/VoxPalm/issues)。[未见 PR](https://github.com/Sorasukiawa/VoxPalm/pulls)。

### R23　[Samuel5945/AgentRMC](https://github.com/Samuel5945/AgentRMC)

按待处理事项汇总多个宿主，消息、状态与回执分开。

- 分支快照 [master · 3962f115f6](https://github.com/Samuel5945/AgentRMC/tree/3962f115f68d6e995ae1dae4c77ff08f2e3aae86)（2026-11-29）。相关提交 [3962f115f6 · 局域网传输与内存使用调整](https://github.com/Samuel5945/AgentRMC/commit/3962f115f68d6e995ae1dae4c77ff08f2e3aae86)（2026-11-29）。
- [发行记录 · v0.6.0](https://github.com/Samuel5945/AgentRMC/releases)，许可标记 [MIT](https://github.com/Samuel5945/AgentRMC/blob/3962f115f68d6e995ae1dae4c77ff08f2e3aae86/LICENSE)。
- 文件 [native/src/core/AgentBridge.cpp](https://github.com/Samuel5945/AgentRMC/blob/3962f115f68d6e995ae1dae4c77ff08f2e3aae86/native/src/core/AgentBridge.cpp)、[native/src/core/AgentWindow.cpp](https://github.com/Samuel5945/AgentRMC/blob/3962f115f68d6e995ae1dae4c77ff08f2e3aae86/native/src/core/AgentWindow.cpp)。
- [未见议题](https://github.com/Samuel5945/AgentRMC/issues)。[未见 PR](https://github.com/Samuel5945/AgentRMC/pulls)。

### R24　[realDGD/VoiRemote](https://github.com/realDGD/VoiRemote)

把设备明确结束、推测达到时限、倒计时分开，并把提醒放在输入法附近。

- 分支快照 [main · 7e863df597](https://github.com/realDGD/VoiRemote/tree/7e863df5973d1be26c62021a89be301b576c6261)（2026-12-04）。相关提交 [df8a18542e · 识别新版微信输入法语音窗口](https://github.com/realDGD/VoiRemote/commit/df8a18542ed8d00533aef4d82ca6577cf488b0fd)（2026-12-04）。
- [发行记录 · 未见 Release](https://github.com/realDGD/VoiRemote/releases)，许可标记 [作者称未选许可证](https://github.com/realDGD/VoiRemote/blob/7e863df5973d1be26c62021a89be301b576c6261/README.md)。
- 文件 [Sources/VoiRemoteCore/VoiceLimitIndicator.swift](https://github.com/realDGD/VoiRemote/blob/7e863df5973d1be26c62021a89be301b576c6261/Sources/VoiRemoteCore/VoiceLimitIndicator.swift)、[Sources/VoiRemoteMac/VoiceLimitReminderRuntime.swift](https://github.com/realDGD/VoiRemote/blob/7e863df5973d1be26c62021a89be301b576c6261/Sources/VoiRemoteMac/VoiceLimitReminderRuntime.swift)。
- [未见议题](https://github.com/realDGD/VoiRemote/issues)。[未见 PR](https://github.com/realDGD/VoiRemote/pulls)。

### R25　[jinsihou19/codex-wand](https://github.com/jinsihou19/codex-wand)

电脑麦和遥控器麦的占用切换，物理短按与长按的时间条件分开。

- 分支快照 [main · ab0772b868](https://github.com/jinsihou19/codex-wand/tree/ab0772b868694612b5a5265584b1e7bee95524fa)（2026-08-30）。相关提交 [b733e3451f · 显示正在使用的语音通路](https://github.com/jinsihou19/codex-wand/commit/b733e3451f447e312e2d27ec5213107ba19a51fa)（2026-08-30）。
- [发行记录 · 未见 Release](https://github.com/jinsihou19/codex-wand/releases)，许可标记 [GPL-3.0](https://github.com/jinsihou19/codex-wand/blob/ab0772b868694612b5a5265584b1e7bee95524fa/LICENSE)。
- 文件 [Sources/XiaomiRemoteBridgeMac/LocalMicrophoneArbitration.swift](https://github.com/jinsihou19/codex-wand/blob/ab0772b868694612b5a5265584b1e7bee95524fa/Sources/XiaomiRemoteBridgeMac/LocalMicrophoneArbitration.swift)、[Sources/XiaomiRemoteBridgeMac/CodexKeybindings.swift](https://github.com/jinsihou19/codex-wand/blob/ab0772b868694612b5a5265584b1e7bee95524fa/Sources/XiaomiRemoteBridgeMac/CodexKeybindings.swift)。
- [未见议题](https://github.com/jinsihou19/codex-wand/issues)。[未见 PR](https://github.com/jinsihou19/codex-wand/pulls)。

### R26　[szhjia/infinite-remote-app](https://github.com/szhjia/infinite-remote-app)

可看到导入包边界检查，以及在系统辅助功能点击前消耗确认状态。

- 分支快照 [main · bbb02c5fed](https://github.com/szhjia/infinite-remote-app/tree/bbb02c5fed519e0d5d248771908f4f428d62d767)（2026-12-03）。相关提交 [bbb02c5fed · 多屏拖动和工作区操作](https://github.com/szhjia/infinite-remote-app/commit/bbb02c5fed519e0d5d248771908f4f428d62d767)（2026-12-03）。
- [发行记录 · v0.0.6](https://github.com/szhjia/infinite-remote-app/releases)，许可标记 [GPL-3.0](https://github.com/szhjia/infinite-remote-app/blob/bbb02c5fed519e0d5d248771908f4f428d62d767/LICENSE)。
- 文件 [Sources/RemoteDesk/PackageArchiveReader.swift](https://github.com/szhjia/infinite-remote-app/blob/bbb02c5fed519e0d5d248771908f4f428d62d767/Sources/RemoteDesk/PackageArchiveReader.swift)、[Sources/RemoteDesk/CodexConversationControl.swift](https://github.com/szhjia/infinite-remote-app/blob/bbb02c5fed519e0d5d248771908f4f428d62d767/Sources/RemoteDesk/CodexConversationControl.swift)。
- [未见议题](https://github.com/szhjia/infinite-remote-app/issues)。[未见 PR](https://github.com/szhjia/infinite-remote-app/pulls)。

## 六、冲突时怎么判断

- **同一个编号可以代表完全不同的设备。** [MiVibe](https://github.com/wyuzhi/MiVibe-Remote)简介和正文的 2 Pro、RC001 信息并不一致。[PocketMic](https://github.com/theziller1230-ai/PocketMic-v2)还保留 RC003 目录名，却明确提示不要据此推断硬件支持。先读自报身份，再分测每种能力。
- **版本更新可能换掉整条驱动路径。** 较早网页摘要中的 Axonkey 技术栈不能代替 R13 当前源树。即使有厂商驱动，也有[蓝牙键盘异常报告](https://github.com/leowzz/axonkey/issues/122)。先保留安全启动、普通用户和当前键盘可用，必要时把附加组件作为独立决定。
- **不同项目不一定是独立证据。** R15、R16、R21 及多个衍生项目存在公开引用关系。发布包可下载和硬件已验收分开记录。新协议、音频解码与测试方案根据可观察行为独立设计，不复用第三方项目代码、素材、测试或二进制文件。表中许可只记录仓库声明，通用依赖、音频驱动、图标和例外须按具体版本另查。
