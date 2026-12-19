# 桌面客户端

适用于 Apple Silicon Mac 与 Windows x64。当前本机构建用于验证，未公开发行。默认只控制本机。[两台电脑互联](link.md)需单独启用。旧的 M0 单次实验与产品功能分开验证。

## 构建和退出

准备环境见[贡献说明](../../CONTRIBUTING.md)。Mac 需要 macOS 14 或更新版本和 Command Line Tools。Windows 需要 x64 MSVC、C++/WinRT 头文件、Windows SDK 和 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)。不关闭安全启动，不安装驱动。首次构建通过 Cargo 下载锁定的开源依赖。

```sh
python3 -B tools/dev.py check
python3 -B tools/build_desktop.py
```

Windows 使用 `py -3 -X utf8` 代替 `python3`。脚本在 `outputs/builds/` 创建按平台、提交与二进制摘要区分的版本目录。Mac 使用本地临时签名。Windows 输出便携程序目录。压缩包和 SHA-256 清单可供本机复核。这条命令不会安装到系统、创建版本标签或上传制品。

启动 Mac 应用或 Windows 目录里的 MoteShift.exe。主窗口关闭后可以从菜单栏或托盘重新打开。彻底退出选择“退出轻遥”。托盘不可用时关窗即退出。程序不会自行注册开机项。用户状态位于 Mac 的应用支持目录或 Windows 的本机应用数据目录中的 MoteShift 子目录。升级或卸载请先关闭应用。不要直接删除数据库来解决待核对状态。

## 关掉大窗口后

- 在主页点「轻面板」，也可从菜单栏或托盘直接打开「前台轻面板」。主窗口和它的网页视图会关闭，轻面板保留五个本机入口。按方向键选择，松开 OK 后打开。Esc 收起。它只负责打开页面，不会从后台拦键或自动开始听写。普通键盘和遥控器在该窗口内按相同方式处理。失焦后请先用鼠标点回面板。
- 主窗口直接关闭会停止收音、控制和互联，保留托盘入口。可执行文件的 `--tray` 参数可只启托盘。若托盘或会话变动通知未就绪则打开主窗口，便于手动锁定。此选项不修改开机设置。
- 收到系统休眠、恢复或会话离开通知后，中断当前操作并锁定轻遥。回到电脑后须主动解锁，重选未完成的操作。没收到通知时不能承诺自动锁定。在「设置 → 通用」查看监听情况，未就绪可点「重新检查」。[Mac 休眠通知](https://developer.apple.com/documentation/appkit/nsworkspace/willsleepnotification)、[会话变动通知](https://developer.apple.com/documentation/appkit/nsworkspace/sessiondidresignactivenotification)、[Windows 电源事件](https://learn.microsoft.com/en-us/windows/win32/power/wm-powerbroadcast)和[会话通知注册](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsregistersessionnotification)由操作系统提供。实际睡眠、快速切用户与外接屏场景另验。
- 复查关窗占用见[本机测量记录](../verification/idle.md)。基础面板不启用蓝牙或麦克风。语音草稿页另有[等下一句](dictation.md)入口。

## 单机操作

[只读验键、临时层与可选快捷键](controls.md)说明按键来源、前台范围和停用办法。

[听写、修订与朗读](dictation.md)说明音源选择、服务范围、凭据和恢复。

- **主页**展示当前电脑、设备与草稿摘要。设备存在不代表已获收音或拦键权限。未接遥控器也可以用鼠标和键盘。
- **切换窗口**只在打开列表时获取目标。没有精确定位能力时只列应用。Windows 的窗口引用限当前列表并有有效期。离开列表后需重新选择。切换不会自动上屏。
- **遥控器**展示 13 个物理位置。练习仅观察前台事件。前台导航映射作用于当前面板的键盘输入，包括系统交付的遥控器方向键和普通键盘同键。不覆盖编辑区或系统原键。默认方向键移动焦点、Return 松开确认、Escape 退出临时面板。没有激活的窗口不接收业务动作。
- **语音草稿**支持输入、词表预览、手动复制、选择性保存和恢复。历史默认关闭。隐私模式下禁止保存、复制和外发，失焦清除临时正文。关闭程序不会自动保存草稿。
- **助手**支持[登记本机任务和核对入队](../decisions/0007-assistants.md)，可打开已识别应用、创建模板并将文字放进草稿。模板只识别 `{{text}}`、`{{project}}`、`{{selection}}`，没有内容时拒绝展开。打开应用不能确认某个任务已经收到内容。
- **快捷操作**可[先预演，再按序执行](../decisions/0009-routines.md)。本机保存的步骤不随配置迁移。
- **设置**控制字号、外观、词表、服务和本机历史。配置导入先预览，保留本机端点与许可。导出文件中的自定义提示词和词条需要自行检查。

## 独立检查

`cargo run --locked -p moteshift-desktop -- --native-test` 只核对原生 JSON 往返。`--self-test` 在临时隔离目录使用合成状态打开隐藏系统网页视图，实际检查全部内置页面、编辑版本、口令预览、任务登记、锁定、隐私及禁止调用设备后才退出成功。两者不读真实窗口、不打开蓝牙或麦克风。设备实验见 [M0 指南](../verification/m0-runbook.md)。

出现目标错位、误发送、输入未释放或未经同意的声音传输，立即使用托盘停止并退出，复核系统状态，保留脱敏证据。不要继续在真实业务窗口试验。
