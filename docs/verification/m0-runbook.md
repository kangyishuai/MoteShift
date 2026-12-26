# M0 复测指南

[首轮结果](m0.md) · [证据模板](evidence-template.md) · [开发流程](../../CONTRIBUTING.md)

## 默认只做离线回放

在仓库根目录运行。Mac 需要 Command Line Tools，Windows x64 需要 Visual Studio 的 C++ x64 构建工具与 Windows SDK。Rust 版本由仓库配置固定。

```sh
python3 -B tools/dev.py doctor
python3 -B tools/dev.py m0
python3 -B tools/dev.py check
```

Windows 把 `python3` 换为 `py -3 -X utf8`。`m0` 先逐行输出合成结果，再按范围列出案例数和四类证据。请保留全部栏目。`check` 还检查仓库、Rust 集成测试和工程工具。两个入口在 macOS 与 Windows 上都只运行对应原生工具的合成自测。它们不打开真实蓝牙设备、麦克风或助手，也不访问外部业务服务。工作区首次准备 Rust 工具链可能需要下载。

[回放入口](../../tools/replay.py)只往 [Rust 进程](../../crates/moteshift-core/examples/m0-replay/main.rs)送入类别、起始环境和事件序列。1,000 次均得到相同计数才输出该条。Python 再和 [预期结果](../../tests/contracts.json)逐项比较。已触发且预期为零的计数也必须返回。漏报、数量不符或事件非法都会失败。运行 `cargo test --locked --test input` 可单独重跑迟到连发的回归测试。

### 已准备 Windows x64 编译环境时

默认从 Visual Studio 安装程序查找 x64 工具链。若当前终端已有自行核验的 MSVC 与 Windows SDK，且没有常规安装记录，可在这个 PowerShell 窗口临时选择现有工具。要求 `VCToolsInstallDir` 指向可信的编译器版本目录，其中有 `bin\Hostx64\x64` 下的 `cl.exe` 和 `link.exe`。事先设置好 `INCLUDE`、`LIB` 和工具搜索路径，确认它们只指向可信目录。环境变量由使用者提供，路径存在不能代替签名验证。

```powershell
$env:MOTESHIFT_USE_MSVC_ENV = '1'
python.exe -B tools/windows_probe.py self-test
python.exe -B tools/dev.py check
Remove-Item Env:MOTESHIFT_USE_MSVC_ENV
```

这个选择只改变[验键工具](../../tools/windows_probe.py)的编译入口。直接调用指定的 x64 编译器，不运行额外的批处理。缺失工具、相对路径、UNC 或设备路径、编译失败都停止，不切换到另一份编译器。CI 忽略这个选择。不会自动安装依赖或启动硬件观察。关闭当前终端也会恢复默认选择。

### 怎样读计数

完整回放通过后会逐项修改内存副本，核实输出改变、缺项和伪造零值都会被拒绝。每项预期只进入一列。重复 1,000 次用来核对确定性，不能乘进通过数量。使用 `python3 -B tools/dev.py m0` 可直接核对本次[分组结果](m0.md)。

| 字段 | 读法 |
|---|---|
| `observed` | 回放确实走到该项规则或合成回调。操作被拒后可能得到 0。所有测试都在离线模型中进行。 |
| `indirect` | 根据另一个受测条件推断，仍须逐项符合预期。不可称为真实接收、界面可见或上线效果。 |
| `unexercised` | 有这类测试入口，但本案没有触发相关路径。例如没有尝试重发，不能宣称重发被拦下。 |
| `unmeasured` | 本回放没有相应的观察接口。 |

后两列保留预期值但不计通过，收到人工补上的 0 也要报错。共用输出中同组其他案例定义的零值可略过，不计入本案。未知字段、额外非零值、重复字段、错序或意外缺项均使整次核对失败。以后接入新的观察时，先用能产生非零值的独立对照验证它，再调整[预期清单](../../tools/contract_rules.py)和[逐案分类](../../tools/replay.py)。

### 哪些数字只能间接说明结果

- **按键与窗口**。`confirm_hint` 读的是面板是否启用。请求旧面板时的 `panel` 也可能来自同一个判断。背景回车、远端回车和提交可能都来自同一个原路放行分支，只能提供一条选路证据。`requested` 反映选窗许可被取走。验键的 `unconfirmed` 只计活跃时输入的释放不明信号。`practice-orphan` 的晚到松键仍在同一个已停止的计数实例上。
- **音频**。`tail_words` 追踪合成尾帧标记，`drafts` 记录终稿获准。两者都不能证明首尾词。`first_audio` 是进入接收状态。切换录音的 `premature_stop` 只检查用另一种结束方式后是否仍在录音状态，虚拟时间没有驱动真实计时器。模拟宿主是否直发由预设决定，`reported_sent` 表示输入了已发事件。`forbidden_payload` 和 `forwarded_secret` 同取一个跨边界许可结果，没有独立读取内容或发送凭据。未出试音报告时，非零报告数为 0 也不能解释成测到了静音。排空中取消时先试读已排队的接收端音频，再检查发送端对迟到终稿的判断。模拟取消通知丢失且接收租期未到时仍能读出一帧，两端不能混为一谈。
- **草稿与目标**。`wrong_recipient` 比较合成写入回调的绑定与模拟焦点。`old_history` 只测旧结果能否接纳，`new_transfer` 只测处理许可。`writes` 是获准后模拟推进编辑版本，`sent` 是提交被接纳。`settled` 既包括已保存也包括明确拒绝。`draft-optimistic` 的最终查询核对的是原始编辑版。文件写入、历史落盘和对端接收须分别实测。
- **助手**。`host_receipts` 指有持久化预留的模拟分派。`wake`、`waking_query` 来自查询许可，追加、再投、模型请求、取消另一轮和宿主接手按相应的模型判断核对。未启动外部助手，不能从这些数字认定任务已经运行、收费或中止。

## 只有已获准的本机实验才执行以下步骤

先保存工作，关闭真实聊天、审批和远控输入。使用普通用户和已配对的设备。确认进入专用测试窗口，再按指定按键。不要在其他窗口试按。一次只运行一种验证。退出窗口会停止该程序，不要用管理员权限重试。原始记录保存在本机，公开处只写脱敏的样本和结论。

### macOS

通过[本机工具入口](../../tools/mac_probe.py)每次运行一种模式。表中参数接在 `python3 -B tools/mac_probe.py` 后。

| 模式 | 如何操作 | 要看什么 |
|---|---|---|
| `self-test` | 无需设备 | 临时编译两个程序，校验计数、协议分支、合成 ADPCM 和应用声明 |
| `inventory` | 只枚举匹配候选 | 设备数量与已有读键权限。没有权限时不自动请求或提权 |
| `window` | 点击开始，再轻按并松开上、下、左、右、OK | HID 和前台窗口分别计数。重复、无按下的松开、缺失都要保留。窗口列可能包含普通键盘输入 |
| `foreground` | 保持两扇窗打开。前台点开始，仅轻按一次 OK 并松开 | 设备与前台窗口各一对，面板只确认一次，背景假草稿回车零次。中途失焦或没开始便退出均不算成功 |
| `isolation` | 仅限已校验同一设备且获得单独授权。点击开始独占，按五键。释放后点击验证恢复，再按五键 | 只对选定设备申请一次临时独占。正常 45 秒截止，另设 55 秒进程保护。失败就验证普通路径，原键仍透传时禁止非抢焦操作 |
| `services` | 需要独立的蓝牙权限 | 只核对已连接的语音服务、设备信息与 HID 关联，不订阅声音 |
| `voice` | 另获短测许可。先核对身份，点准备，等明确提示后才按住语音键，说约 3 秒再松开 | 核对能力、起流、帧长、非静音样本和停止原因。失焦、拒绝、连接变化、取消或 6 秒上限均停止 |

[验键程序](../../platform/macos/m0/KeyCheck.m)只计五键，在窗口主动开始后接收指定设备的事件。失焦、拔除或结束即停止。独占不是常规运行条件，拒绝后不要修改系统映射。输入监控和蓝牙属于不同权限，参见 [Apple 输入监控说明](https://support.apple.com/guide/mac-help/control-access-to-input-monitoring-on-mac-mchl4cedafb6/mac)。

[蓝牙程序](../../platform/macos/m0/MoteShiftVoice.m)在 `local/tools/m0/` 的版本子目录中构建本机临时签名应用，只声明[蓝牙用途](https://developer.apple.com/documentation/bundleresources/information-property-list/nsbluetoothalwaysusagedescription)。它核对系统 HID 的关联标识和已连接的语音外设，拒绝多个语音候选。测试程序只支持明确声明 16 kHz IMA ADPCM、按住模式和 120 字节帧的分支。不写主动开麦或延长录音命令，不设置系统音源，不保存、回放、上传音频。查看 [Voice over BLE 协议](https://wangefan.github.io/linux_kernel_driver/resources/Google_Voice_over_BLE_spec_v1.0.pdf)第 3、4 节和[本地解码自测](../../platform/macos/m0/Signal.h)。

第一包等待从起流控制通知算起。停止后若报告 `unsupported_profile`，原样记录这次失败。再次测试需要用户重新打开并主动确认。不降低校验条件，不把无声段当作成功。完成后关闭程序，按需在系统设置中撤销该测试应用的蓝牙权限。应用和计数均不随 Git 发布。

### Windows x64

运行 `py -3 -X utf8 tools/windows_probe.py self-test`。只有已获实机授权时，才用 `inventory` 和 `window`。保持 Secure Boot。窗口出现后点击开始，依次轻按上、下、左、右、OK，松开后再按下一键。

[Windows 程序](../../platform/windows/m0/KeyCheck.cpp)通过 [Raw Input](https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-input)和 [HID 属性](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidsdi/nf-hidsdi-hidd_getattributes)选择唯一匹配的键盘集合。只在前台统计五个键。读不到属性、同名候选不唯一或设备变化时，不依据按键时间猜来源。系统可为同一设备提供多个集合，因此数量不能当作物理设备数。它不安装驱动、不抑制原键。系统窗口列与遥控器列分别计数。观察到事件不能证明面板可在后台安全工作。

另开一轮，只在 Windows 直连实体键盘上轻按 ↑，用鼠标停止。预期窗口 1 对，遥控器 0 对。分别记录启动前、启动成功后与停止后的数字。若前台未开始、本轮未清零、设备变化或来源不符，应停止核对，不能把原有数字当作新一轮实测。

[本轮临时分组对照](m0.md)额外检查了蓝牙设备组。仓库的五键窗口没有这些附加列。复查时可在只读观察中按下列顺序核对计数，记录 UU 是否开启和屏幕模式，不能用远程模拟键替代实体键盘。

1. 先用直连实体键盘按 ← 两次，再用遥控器按 → 一次，松开后再按下一键。预期窗口分别为 2、1 对，遥控器分别为 0、1 对。
2. 另开一轮，直连键盘按 ↑ 两次，停一秒，遥控器按 ↑ 一次。分步核对遥控器列依次累计 0、0、1 对，窗口列 1、2、3 对。若只有终值，就只报告总数。
3. 按下和松开、孤立松开、连发独立记录。设备与窗口两条消息流各自计数。前台观察中设备变化、超时、失焦或释放不明都要单列。本机屏幕不可用就暂停。恢复后按新的环境另开一轮。

## 记录、失败与回退

1. 环境注明平台、系统、固件、连接角色和权限。按下、松开、重复、漏键、业务副作用及样本总数独立记录。不要粘贴设备地址或个人路径。
2. 误投、错绑、误批、未经确认的录音或无法释放均为阻断项。停止当前实验，关闭窗口，检查原键盘与遥控器仍按系统路径工作。第三方已收到的内容不可承诺撤回。
3. 原生程序没有安装驱动、开机项或后台服务。退出后可清理专用构建目录，保留证据。代码回退走独立 revert PR。不得靠重新启用旧指令、旧授权或送出积压内容恢复状态。
