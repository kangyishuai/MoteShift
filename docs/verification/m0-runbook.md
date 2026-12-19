# M0 复测指南

[首轮结果](m0.md) · [证据模板](evidence-template.md) · [开发流程](../../CONTRIBUTING.md)

## 默认只做离线回放

在仓库根目录运行。Mac 需要 Command Line Tools，Windows x64 需要 Visual Studio 的 C++ x64 构建工具与 Windows SDK。Rust 版本由仓库配置固定。

```sh
python3 -B tools/dev.py doctor
python3 -B tools/dev.py m0
python3 -B tools/dev.py check
```

Windows 把 `python3` 换为 `py -3 -X utf8`。`m0` 逐行输出各案例的实测计数。`check` 还检查仓库、Rust 集成测试和工程工具。两个入口在 macOS 与 Windows 上都只运行对应原生工具的合成自测。它们不打开蓝牙设备、麦克风、助手或网络服务。工作区首次准备 Rust 工具链可能需要下载。

[回放入口](../../tools/replay.py)只往 [Rust 进程](../../crates/moteshift-core/examples/m0-replay/main.rs)送入类别、起始环境和事件序列。1,000 次均得到相同计数才输出该条。Python 再和 [预期结果](../../tests/contracts.json)逐项比较。缺少零值、数量不符或事件非法都会失败。运行 `cargo test --locked --test input` 可单独重跑迟到连发的回归测试。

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

## 记录、失败与回退

1. 环境注明平台、系统、固件、连接角色和权限。按下、松开、重复、漏键、业务副作用及样本总数独立记录。不要粘贴设备地址或个人路径。
2. 误投、错绑、误批、未经确认的录音或无法释放均为阻断项。停止当前实验，关闭窗口，检查原键盘与遥控器仍按系统路径工作。第三方已收到的内容不可承诺撤回。
3. 原生程序没有安装驱动、开机项或后台服务。退出后可清理专用构建目录，保留证据。代码回退走独立 revert PR。不得靠重新启用旧指令、旧授权或送出积压内容恢复状态。
