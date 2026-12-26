# RC003 与双机通路核查

2026-12-19 技术调研。厂商文件、源码、用户报告和设计建议分别判断。[项目证据](../research/projects.md)可回查具体版本。原调研没有连接硬件。后续在一台 Mac 和一台 Windows 电脑上做了局部验证，数据、失败项和范围见[M0 记录](../verification/m0.md)。

## 一、能配对、能读键、能改键、能收音是四次不同的判断

[小米产品页](https://www.mi.com/xiaomi-bluetooth-remote-2-pro)确认零售型号 RC003-MS、蓝牙 5.4、近场语音和独立信号源键，列举的是电视生态。Mac 和 Windows 的依据来自第三方实现和用户报告，不能当作小米对电脑的兼容承诺。

| 能力 | Apple Silicon Mac | Windows x64，保持安全启动 | 可以怎样证明 |
|---|---|---|---|
| 系统配对 | 多个 Swift 项目及 RC003 使用报告，优先试系统配对 | 有 Win10 19045 与 Win11 的不同项目记录，不能替代指定蓝牙适配器测试 | 系统配对后，按键可归到对应设备。再验证设备信息和语音服务，排除其他同类外设干扰 |
| 区分实体键 | IOHID 可观察报告。多个项目列 13 键，某些固件的并发键不同 | Raw Input 区分来源。普通键较有把握，返回、音量和部分特殊键不保证交付 | 逐键记录按下、松开、长按和原动作。切换显示语言、不同键盘布局和休眠后复测 |
| 消除原动作 | 可尝试设备独占。失败时只观察，经过授权及回滚测试再考虑设备级映射 | 读到来源不保证能吞掉对应按键。普通用户权限下逐设备可靠抑制是最大未知 | 前台无害编辑器、实体键盘和遥控器交替或同时按同一键。分别统计系统、轻遥、UU 和目标动作 |
| 电量 | 有 CoreBluetooth 读取、通知及轮询实现 | 有 WinRT 读取和订阅代码及作者样本 | 读到合法数值才显示，附最后更新时间。用真实变化确认通知，过期、拒绝和没有该服务均显示“未知” |
| 内置麦克风 | 有 RC003 样本的 ATVV 语音和虚拟输入案例。输入法收到声音仍须验证 | 有 WinRT、其他 BLE 客户端和解码案例。VB-CABLE 等仅在向其他软件供音时需要 | 分别验收首个有效音频包、解码后人声、目标应用实际输入、首尾词及停录。不能只看电平动了一下 |
| 唤醒恢复 | 用户报告过唤醒后首按只重连 | 存在断流、补键和驱动恢复问题 | 连接、读键、语音各自恢复。任何一条未就绪都不能亮成“全部正常” |

**身份核对。** `2717:32B8` 只能筛选候选。首次先确认中立测试窗口已获得焦点，再按候选方向键。普通按键只证明 HID 来源。结合自报型号、软件、固件、PnP、服务和系统关联证据分别核对两个通路。Windows 可查[设备分组](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/container-ids)。无法唯一关联时取消自动绑定，只保留一只候选后分测语音起停。多候选时拒收另一只的声音，身份变化重新核对。

**重要反例。** [OpenRemoteAssistant 的设备检查](https://github.com/ru-gong/OpenRemoteAssistant/blob/6fd396b651355df6622c06c1f11c46a18666d889/apps/macos/Sources/DeviceProfile.swift#L52-L72) 固定了软件 A.7.0.6。[议题 1](https://github.com/ru-gong/OpenRemoteAssistant/issues/1) 报告的样机是固件 2671、软件 A.7.0.7，曾被拒绝绑定，后经作者之外的本地试验可收音。多个变量同时改变，不能认定某一种缓冲策略就是修复。轻遥对新组合只开放识别与无副作用的探测，按能力逐项放行。首轮样机也报告了固件 2671 与软件 A.7.0.7。其余组合仍需分别验证。

### 轻遥如何查看电量

[独立读取](../engineering/controls.md)只核对已连接的一只设备，不开启语音、配对、扫描或后台轮询。核实身份与[电池服务](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/BAS_v1.1/out/en/index-en.html)后才显示这次读数。两分钟有效期和 20% 提醒线是产品选择。真正的可读性、变化速率和断连表现仍需在每种固件、适配器和系统上分别核对。

### 13 个物理位置怎么查

这是测试候选清单，键值供辨认用。以眼前这只遥控器及其实际报告为准。参考 [按键记录](https://github.com/zmyisme/dsh-xiaomi-remote-2-pro/blob/main/docs/EVIDENCE.md)、[Windows 键值映射](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/crates/sayall-windows/src/raw_input.rs#L405-L434)和 [Mac 侧观察](https://github.com/kuaner/rckeys#readme)。表中每一个“可读”仍需另验能否阻断原动作。

| 键 | Mac 候选 | Windows 候选 | 最先排除的风险 |
|---|---|---|---|
| 电源 | 可能为系统电源用途 | 可能缺失或走系统电源路径 | 暂停全局改绑。先保存工作，不用它当唯一紧急键 |
| 语音 | HID 按键与 ATVV 控制可能同时到达 | 可能是 F5，另有 ATVV 事件 | 标准键刷新网页、触发原生听写与轻遥同时启动 |
| 上 | 上方向 | 上方向 | 交给系统或轻遥之一连发 |
| 下 | 下方向 | 下方向 | 列表到底不能误选下一组 |
| 左 | 左方向 | 左方向 | 不与文本光标移动重复 |
| 右 | 右方向 | 右方向 | 不与媒体快进重复 |
| 中间确认 | Return | Enter | 漏到聊天框就可能发送，绝不能默认批准 |
| 返回 | [原生对照](../verification/m0.md)一次见 `0x07/0xF1`，仅作练习候选 | 部分路径没有键盘事件 | 取消另有托盘和超时。不可假设返回就是退格 |
| 主页 | Home 或设备用途 | 常见 Home | 实体键盘 Home 不受影响 |
| 菜单 | [原生对照](../verification/m0.md)一次见 `0x07/0x65`，网页可能弹出菜单 | 可能打开上下文菜单 | 没接管前不做浮层入口 |
| 音量加 | 可能有媒体键副作用 | 与返回一样可能不交付 | 测本机和远端实际音量，不能双加 |
| 音量减 | 可能有媒体键副作用 | 与返回一样可能不交付 | 区分正负，不拿音量键做唯一解锁组合 |
| 信号源 / TV | 可有键盘用途 | 可能是反引号，也可能没有 | 代码编辑器中容易留下字符，必须实测 |

不要根据枚举里的静音、频道或其他型号的按键多画实体位置。Mac 上有[同按无第二个 usage 的样本](https://github.com/kuaner/rckeys#readme)。单手操作按“先按一下进入，再按另一键选择”设计，不依赖和弦。需要拖动时用独立状态。长按 OK 拿起，松手后方向移动，再按 OK 放下。普通手势缺少松键且被新键替代时结束旧动作，不把有意锁定的拖动当成漏松键。超时、急停或失联时终止。无可靠释放机制则禁用。

### 操作系统到底给了什么

**Mac。** [输入监控](https://support.apple.com/guide/mac-help/control-access-to-input-monitoring-on-mac-mchl4cedafb6/mac)、[辅助功能](https://support.apple.com/guide/mac-help/allow-accessibility-apps-to-access-your-mac-mh43185/mac)、蓝牙与系统麦克风是不同授权。原始 BLE 包不等同于打开电脑麦克风，使用系统音频输入及接收它的应用分别验证。只展示窗口标题列表时不需要截屏，缩略图以后按需请求录屏权限。按用途逐项申请，拒绝后在应用内提供“去哪里恢复”和“再测一次”。

[IOHIDDeviceOpen](https://developer.apple.com/documentation/iokit/1588670-iohiddeviceopen) 有[独占选项](https://developer.apple.com/documentation/kernel/1644502-anonymous/kiohidoptionstypeseizedevice)，不保证每个蓝牙键盘集合都允许。SayAll 有[独占失败转监听](https://github.com/HD838A/remote-mic-app/blob/8ac4e6a4b21660132b77dae69a422d6ee8378e75/Sources/RemoteMic/HIDRemoteMonitor.swift#L1046-L1085)的分支，rckeys 则报告得到权限后仍会被拒绝。另一条路是设备限定的重映射。[Apple TN2450](https://developer.apple.com/library/archive/technotes/tn2450/_index.html)介绍的是存续于键盘服务生命周期的映射，不能推断在新系统上天然按应用隔离。目标设备能否精准限定、已有映射照原样保留、崩溃后可恢复，三项都过才允许用户选用。映成 F21 也可能触发其他应用，不可当作无害空键。

**Windows。** 微软说明[系统键盘顶层集合由系统独占](https://learn.microsoft.com/en-us/windows-hardware/drivers/hid/top-level-collections-opened-by-windows-for-system-use)。[Raw Input](https://learn.microsoft.com/en-us/windows/win32/inputdev/about-raw-input)能分辨来源，[RIDEV_NOLEGACY](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-rawinputdevice)针对本应用的传统消息，不能用它保证另一应用收不到这只遥控器的键。[低级钩子](https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc)可以影响传递，但[事件结构](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-kbdllhookstruct)没有 Raw Input 的设备句柄，还可能因超时失效。用“上一次是谁按的”决定这一次吞谁，有错拦真实键盘的风险。[一个实现明确记录了这种代价](https://github.com/ru-gong/OpenRemoteAssistant/blob/6fd396b651355df6622c06c1f11c46a18666d889/apps/windows/src/OpenRemoteAssistant.Win/HidBridge.cs#L4-L31)。

[Remote Buddy](https://github.com/zfdang/remote-buddy-windows/blob/d997f49afaf2b7d0ce944a750b37ab4202e8e3cb/src/RemoteBuddy.Core/Remotes/Xiaomi/XiaomiRemoteDefinition.cs#L72-L92)保留原生方向和确认。[SayAll 的 ETW 路径](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/crates/sayall-windows/src/bthport_etw.rs#L1-L11)解释为何额外的蓝牙追踪能观察某些键。涉及敏感流量和特权配置，不能充当普通权限的普适拦截能力。另有[设备重新绑定与恢复逻辑](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/crates/sayall-windows/src/d2_binding.rs#L1-L28)，其依赖特权组件和设备状态变更。代码还处理了恢复失败，不能由此承诺不同系统都能无损恢复。[Axonkey 的 RC003 使用报告](https://github.com/leowzz/axonkey/issues/121)也提示，蓝牙设置显示已连接时，输入驱动和声音仍可能分别失败。首选无额外驱动，排除系统进程注入和持续敏感追踪。若以后单独评估第三方驱动，先看[签名与完整性](https://learn.microsoft.com/en-us/windows/security/operating-system-security/driver-security/kernel-mode-code-signing-and-integrity)、精确包版本、授权条款、内存完整性兼容和卸载恢复，保留 Secure Boot，不为通过测试关闭系统防护。[SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput)还受完整性级别限制。管理员窗口、UAC 安全桌面、登录屏和锁屏不作为正常注入目标。

**两端共同的停止线。** 对每个“设备 × 系统版本 × 键 × 场景”保存未见、只读、系统直通、已验证接管或冲突。只有已验证可安全控制的键才可重映射。练习和口袋锁最多保证轻遥自身不执行，无法拦截系统原动作时必须明示，禁止在聊天框里试按确认键。连接一变就停掉旧动作，不能用事后补发或紧接一个撤销键来抵错。 非抢焦面板只接受已隔离整组操作键。不能依赖[可能超时失效的低级钩子](https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc)单独保证。不可用时没有 OK 提示，仅可使用安全替代键、主动聚焦的测试面板或托盘。

## 二、语音最容易在哪一步丢掉

**已查到的链路。** [蓝牙 HID over GATT](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/HOGP_v1.0/out/en/index-en.html)负责输入报告。[蓝牙编号表](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Assigned_Numbers/out/en/index-en.html)给出可选电池服务 `180F` 和电量 `2A19`。两者都不能保证系统自动出现遥控器麦克风。另有一条 Android TV Voice over BLE（ATVV）通路。网上可见的 [v1.0 协议副本](https://wangefan.github.io/linux_kernel_driver/resources/Google_Voice_over_BLE_spec_v1.0.pdf)用于对照公开实现，小米未在该资料中承诺电脑兼容。核心判断交叉看以下三处。

- [Mac 的 ATVV 定义](https://github.com/HD838A/remote-mic-app/blob/8ac4e6a4b21660132b77dae69a422d6ee8378e75/Sources/RemoteMic/ATVVProtocol.swift#L4-L40)与[蓝牙桥](https://github.com/HD838A/remote-mic-app/blob/8ac4e6a4b21660132b77dae69a422d6ee8378e75/Sources/RemoteMic/XiaomiBluetoothBridge.swift#L274-L275)分别处理音频和电量。[Apple 订阅文档](https://developer.apple.com/documentation/corebluetooth/cbperipheral/setnotifyvalue%28_%3Afor%3A%29)说明了如何申请通知。
- [Windows GATT 客户端](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-client)提供服务发现、读写和订阅。[SayAll 的 WinRT 路径](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/crates/sayall-windows/src/ble.rs#L56-L67)有电量与语音特征，且[处理了起流顺序及长按](https://github.com/GetSayAll/remote-mic-app-windows/blob/8466e45da8634c2104da1ca0aa85ef4d3c41d40a/crates/sayall-windows/src/ble.rs#L3766-L3807)。
- 当前 [remote-bridge-hub 实际代码](https://github.com/2655ai/remote-bridge-hub/blob/6c9e9f9e68a1f82b403f482625d96e4b4ef169b7/source/bridges/xiaomi/atvv_record.py#L29-L52)也使用 AB5E 系列。[另一项目早期设计](https://github.com/godarrenw/mi_remote_control/blob/main/DESIGN.md)提过 6E40 系列差异，因此不能凭一篇笔记固定协议。先看服务、特征属性、能力应答及实际声音，再选择对应解码配置。不向未知服务盲写。

**建议测法。** 在授权且需要使用时，先确认控制和音频通知订阅成功。公开实现中 AB5E0001 是服务，0002 为发送，0003 为音频，0004 为控制。可将单声道 IMA ADPCM、16 kHz、120 字节有效载荷作为 RC003 样本假设。若是每样本 4 位，120 字节对应 240 个样本，约 15 毫秒。另算包头和碎片，不能把每个蓝牙通知都当完整帧。读取能力和会话标识，分别测先报按下再起流、直接起流、丢包、迟到结束和快速重按。能力响应不匹配就停在“按键可用，遥控器语音待适配”，不能用乱码蒙混过关。

| 观察到什么 | 还差什么 | 用户应该看到什么 |
|---|---|---|
| 系统已配对，按键有报告 | 语音通路可能未连接 | “按键可用，语音连接中” |
| 按键或启动通知到了 | 没有任何音频帧 | “正在准备，请稍候”，不能假装正在录音 |
| 音频包连续到达 | 可能解码失步、噪声、全零或没有目标录音 | 只有解码电平与时间连续性合格才显示有声音。无效段要求重说 |
| 桥接器输出有电平 | 软件可能还选着笔记本麦克风 | 明示当前设备名。用目标侧独立录音对照才标记链路已验 |
| 输入法出现录音框 | 它还可能自己停录或自动提交 | “输入法处理中”。没有终态证据就不显示写入或发送成功 |

[首按只重连](https://github.com/HD838A/remote-mic-app/issues/1311)、[长按提前停](https://github.com/GetSayAll/remote-mic-app-windows/issues/592)、[闲置后噪声被识别成文字](https://github.com/fanxeon/mi-ao/issues/2)分别是不同用户的报告，最后一例中的根因仍需复现。建议分别测试直接解码、解码后送虚拟输入，以及第三方快捷键配合虚拟输入。首条已缺词时先查蓝牙，只有第二条缺词时查输出队列，只有第三条缺词时查软件建流与停录时机。

**首字与尾音。** 提示反馈不等麦克风就绪。按下即收可用音频，识别连接和下游打开并行，待下游就绪后按序交付已收到的短缓存。对于实时虚拟麦克风，缓存会增加端到端延迟，初测 0、80、160 毫秒三档。如果蓝牙唤醒前声音根本没到电脑，任何缓冲都救不回来。默认不常开电脑麦克风。参考[音频队列排空的修订](https://github.com/godarrenw/mi_remote_control/pull/23)，仅在正常结束且授权仍有效时接收同会话在途帧，先让输出尾音排空再结束下游。分别测无等待、80、160、300 毫秒上限，按终止事件、帧序号和实际剩余量尽早结束。不能把这段尾音拼到下一次录音。

**点击录音的限制。** 物理松键若让遥控器固件停流，应用层再按一次停止的开关不能让它继续发声。[一只 RC003 的测试](https://github.com/HD838A/remote-mic-app/issues/355)报告约 60 秒停止，续期和重开都未奏效。不能预设所有批次都遵循同一上限。先单测短按释放后是否持续、中途是否需要续期、何时硬停，覆盖 3、6、15、30、60、75 秒和多次快速切换。无法持续时，遥控器内麦只给“按住说”。用户主动选择电脑麦克风后才给“点一下开始、再点停止”。禁止静默切麦补录。 点按模式由有上限的录音会话续期，按住模式由实体键续期。两者都受断线和撤权约束。

**虚拟音频的代价。** 轻遥直接识别不需要虚拟声卡。对第三方应用供音才考虑以下选项。

| 目标机 | 通路 | 成本和验证 |
|---|---|---|
| Mac | [BlackHole](https://github.com/ExistentialAudio/BlackHole)等现有回环，轻遥只输出到专用设备，接收软件选择同一设备输入。也可长期评估[自有音频服务插件](https://developer.apple.com/documentation/coreaudio/creating-an-audio-server-driver-plug-in) | 额外安装、权限、签名、采样率、系统升级、耳机热插拔及卸载恢复。自有插件还需要独立签名、进程间供数和崩溃静音。先评估已装设备能否专用，禁止默认送扬声器 |
| Windows | [VB-CABLE](https://vb-audio.com/Cable/)播放端为 CABLE Input，接收软件录音端为 CABLE Output | 管理权限、安装及可能的重启、系统安全策略、驱动版本与设备独占。确认软件真的选中了录音端。自研内核虚拟声卡暂缓 |
| 两端 | 直接触发宿主自己的听写 | 已有可用麦克风就无需虚拟设备。软件可能只用默认通信设备，可能在启动时锁定，也可能不接受模拟按键。不能保证后台定向或取消 |

[微信输入法](https://z.weixin.qq.com/)与微信聊天应用的语音入口要分开验。[豆包输入法](https://shurufa.doubao.com/pc)展示了包括单击在内的语音功能。公开页不足以证明它们提供可靠的跨应用录音状态 API。逐个记录版本、触发式样、允许更换的设备、语音去向、是否自动写入或发送、切窗和停止行为。[独立中继项目](https://github.com/ru-gong/tablet-remote-voice/blob/2b87056d225596dc13821555dde0d00f126199db/mac/Sources/TabletVoiceMac/Audio.swift)提供了只写指定虚拟输出的参照，发送端是 Android 平板。默认先让目标应用**单独**选麦克风。只能切系统默认值时，明确提示会影响其他软件。获准后单次记录原设备标识及角色，只在当前仍是本次设定且原设备在线时恢复，用户中途另选的设备不能覆盖。应用内固定选项无法读取时给出提示和手动恢复步骤，不能谎报已恢复。 专用端点不保证只有一个应用收音。[Windows 共享模式](https://learn.microsoft.com/en-us/windows/win32/coreaudio/exclusive-mode-streams)允许多个客户端同时使用。必须测试输入法与会议软件并开，不能证明独占时明示共享风险，敏感应用禁用该通路。

## 三、UU 的三个问题要分别回答

### 证据和时间线

| 证据 | 能证明什么 | 不能证明什么 |
|---|---|---|
| [网易电脑控制电脑](https://uuyc.163.com/help/20241203/40220_1197651.html)和[控制 Mac](https://uuyc.163.com/help/macos.html) | 两类桌面端可参与远控，控制中心有声音选项 | 听得到远端播放，不代表可以给远端送麦克风 |
| [网易麦克风直连帮助](https://uuyc.163.com/help/20260311/40220_1286300.html) | 这份帮助要求双方至少 4.17.0，被控端列 Windows，Mac 被控写为暂不支持。Windows 接收程序可选择网易虚拟输入 | 不能用一份旧文档否定所有后续版本 |
| [网易 2026-04-10 指南](https://uuyc.163.com/blog/micophone.html) | 说明 Windows 和 Mac 控制端入口、录音调用和目标软件可能需重启 | 未提供任意音频数据写入协议，也没有完整双向版本矩阵 |
| [12 月 1 日用户反馈](https://linux.do/t/topic/3280666)和[12 月 15 日网易 UU 远程账号发布](https://m.weibo.cn/2/detail/5376455890703431) | 有 Mac 4.49.1（638）直连反馈，官方账号也宣布 Mac 端新增该功能 | 公告未明确每种主被控组合。无法据此断言本机 Windows 主控、Apple Silicon 被控和任意虚拟输入的组合一定可用 |
| [官网下载](https://uuyc.163.com/download/) | 调研时桌面端显示 4.51.0 | 版本号不能证明虚拟麦克风已加载、允许外部写入或对端正确收音 |
| [网易被控静音排查](https://uuyc.163.com/blog/guide-voice-20250617.html)与客户端的被控静音选项 | “被控端静音运行”的设计目标是远端音箱安静、控制端仍能听。旧版存在无活动输出端点等异常 | 它与手动把系统音量拉到零、关闭本机播放、关麦、Mute 某个应用是不同操作 |

被控播放、控制端上行、第三方音源写入必须分别验证。不要通过设备名称、界面文案或账号在线推断音频可用性。

### 分方向给出可用路径

| 遥控器所在机 → 目标机 | 被控播放回传 | 控制端麦克风上行 | 第三方提供原始声音 |
|---|---|---|---|
| Windows → Mac | [官网功能页面](https://uuyc.163.com/features/mac/)收录了 Mac 被控时的立体声使用反馈。分别测远端扬声器与本机回放 | 新版有支持信号，**该方向待验**。要在 Mac 目标应用实录验证 | 没有查到公开的 UU 写入 PCM 接口。可试 UU 是否能选 Windows 已有虚拟录音端。优先用轻遥自有音频通路到 Mac 专用虚拟输入 |
| Mac → Windows | Windows 播放回 Mac。试开关被控静音 | 有官方主控步骤和 Windows 被控说明，版本、权限、目标应用仍需实测 | 可试 Mac 专用输入能否被 UU 采集。独立通路到 Windows 则由接收端写 CABLE Input，目标应用读 CABLE Output |
| 不开 UU 的双机 | 没有 UU 播放回传，提示音和朗读默认留手边 | 轻遥单独配对。默认识别在来源侧，跨机只送用户确认的文字 | 要用远端自己的输入法才传原声，接收端必须明确选麦且确认对端许可 |
| 单机 | 只用本机选定输出 | 不需要网络配对 | 内部识别直接使用音频。交给其他软件才需要可见输入设备 |

**关键区别。** 一块虚拟录音设备可能只接受 UU 自己的数据。能在输入法中选中它，与第三方能像向扬声器一样把音频写进去，是两种能力。没有公开契约时不把 UU 插件当通用音频线。也不默认改变系统输入来赌它会选对。

### Windows 看 Mac 时，怎样做到按一次只有一个结果

1. **平常还要用键鼠远控。** UU 正常控制，仅在明确给远端页面发送回车时，确认键若已被系统当 Enter 并可靠透传，就由 UU 独占这次投递。轻遥此时只显示“确认由 UU 处理”，绝不在本机再模拟 Enter，也不发第二份到 Mac。无法知道目标焦点时，不用这条路执行发送、删除、审批等操作。 直通键不能用于后台浮层选择。需要浮层时按整组隔离条件另验，失败时只读并说明系统仍可能响应。
2. **需要轻遥直接控制 Mac。** 可在双方至少 4.40.0 时尝试[官方观看模式](https://uuyc.163.com/help/viewonly.html)。该模式停止转发键鼠、触屏和外设输入，代价是普通键鼠也不能继续通过 UU 操控。再验证物理键在 Windows 本地没有副作用、目标身份有效、只由接收端执行一次。观看模式本身不解决 Windows 本机原生键。没有可靠证据时，禁止同一键走双路。用户可换成已验证安全的触发键或原应用控件。未经证实的模式切换、全屏退出、重新连接立即使旧校验失效。
3. **想交给 Mac 输入法。** 默认先关 UU 麦克风直连，Windows 只解码和传送这一段声音，Mac 接收器输出到专用虚拟输入。输入法选定它，完成校准并证实只写草稿后才触发一次。另行允许直发见下一条。也可单测 UU 直连方案，若确实能取到正确音源，关掉轻遥的原声转发。两种路径都不做第二轮识别。不能确认 Mac 收音时，当次停下并提供“改用轻遥生成文字”，不可偷偷补发。
4. **两种结束方式。** 正常完成才排空同段尾音并结束触发。取消、急停、撤权或触发隐私限制时，先原子作废该段并停止新提交，清除未发送缓存。接收端收到取消或超时后拒收迟到帧与结果、释放本方按键。无法证明释放不会触发外部提交时默认只打开应用，显式选择直发需另行确认。逐次记录释放前后的宿主提交。外部已收部分可能单独发出，不能声称撤回。两种方式都只恢复本次占用的设备，不覆盖用户后续改动。禁止把播放回传混进上行。

### 下一轮的最小实机对照

在空白测试应用中完成，每步只改变一个条件。双方记录客户端版本、主被控方向、OS、CPU 架构、蓝牙适配器、音频设备名及选路、远控模式。不要在真实聊天或审批框里测试。

| 试验 | 操作和观测 | 通过标准或失败处理 |
|---|---|---|
| 键盘路径 | 两方向分别测 UU 关闭、正常、观看三态。在测试聊天框预置假草稿，测面板选择、切前台与拦截失效，交替按实体键盘同键 | 给页面回车时目标 1 次。给面板确认时面板 1 次、原窗口 0 次。失去隔离时只读并撤提示，不让用户按危险键。若实际漏键即不通过 |
| 播放 | 在被控机播放无隐私短音，交叉测试“播放被控端声音”和“被控端静音运行”，再单独测系统静音 | 分开记录左右两台实际出声位置。两开时预期只在控制端听见。前开后关可能两端响，前关后开预期都不响，两关通常只在被控端响。均为预期，按实际端点复核 |
| 上行 | 暂停自有桥。先电脑麦，再换已有虚拟录音源。给两个源不同的测试词或标记音，目标应用新开及已开各测一次，再开第二个接收软件 | 只有目标实际录到指定标记、另一路静音、停止后无尾随才算通过。控制中心动效或可枚举设备均不足 |
| 自有传音 | 关闭 UU 麦。对 160 毫秒非空队列分别测正常完成、取消、急停、撤权与隐私切换，再做掉线、换设备和快速重按 | 只有正常完成保留尾音。发送端在作废后新增提交为 0，接收端从收到撤销或到期起不再交付。新段无串音，不外放，不切到另一台电脑 |
| 切回普通使用 | 原麦恢复，测试会议应用、用户手动改选、应用重启、电脑休眠 | 有权恢复的状态一致。不能自动恢复就展示原设备名、当前位置和恢复入口，不改用户后来的选择 |

**为什么不能只做“防抖”。** 一次物理按键经 UU 与轻遥分别到达，UU 事件通常没有轻遥的动作编号。按时间合并会吞掉真的快速双击，也拦不住慢到的第二次。解决办法是先让一条链路拥有该动作。轻遥内部再按动作编号去重，不能承诺替另一个软件消除重复。
