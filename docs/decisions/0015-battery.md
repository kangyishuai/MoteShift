# ADR 0015 前台单次查看遥控器电量

2026-12-19 UTC，桌面客户端试用。A01、A04、A07，对应 [T01 和 T02](../verification/scenarios.md)。沿用[原生桥接](0006-desktop.md)和系统蓝牙库。无新依赖、服务费用、驱动、后台扫描或持久设备表。

## 选择和限制

曾经必须先准备语音才有机会上报电量。独立查询只需要身份和电池服务。每次确认后临时访问，允许更早发现低电，同时避免在后台持续订阅或唤醒设备。代价是看不到两次查询之间的变化。数值只表示最近一次读取，不能证明当前在线、能收音或可拦截按键。

- macOS 先检查[现有授权](https://developer.apple.com/documentation/corebluetooth/cbmanager/authorization-swift.type.property)，只从[已连接的设备](https://developer.apple.com/documentation/corebluetooth/cbcentralmanager/retrieveconnectedperipherals%28withservices:%29)中匹配唯一 HID 的蓝牙标识和原登记实例。蓝牙委托异步处理，结束时取消当前任务的连接并释放断开观察。没有身份映射就拒绝。
- Windows 从已连接且已配对的候选核对 HID 容器，拒绝冲突。打开前检查[设备访问状态](https://learn.microsoft.com/en-us/uwp/api/windows.devices.enumeration.deviceaccessinformation)。按[系统接口约定](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.bluetoothledevice.fromidasync)在 UI 线程发起打开，转到后台限时等结果并核对设备 ID、配对、权限和连接。系统决定访问是否需要额外确认。状态不明时不尝试提升权限。
- 两端确认型号、厂商、产品标识后只读 [Battery Level](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/BAS_v1.1/out/en/index-en.html)。独立查询不发现语音服务、不订阅音频、不发送语音控制。常规遥控器收音可以附带读取，缺电量本身不构成声音故障。

## 取消和证据

准备和读取阶段分别最多 30 秒。读取只接受当前请求、原视图、原设置和当前前台许可下的一份回执。失焦、取消、超时、换设备或锁定后拒绝后续结果。串行提交内存样本前核对许可，锁内不等系统操作。系统调用可能仍在返回途中，不能承诺已撤回已发出的读取。Windows 电量任务停止时释放本方使用名额，旧任务只回收自己的对象。读数在刷新设备、失焦或两分钟后失效。

离线检查覆盖[原生字节与产品标识](../../platform/Battery.h)、[所有电量字节和时间边界](../../crates/moteshift-core/src/battery.rs)、[任务取消、重复和迟到](../../apps/desktop/src/media/battery.rs)及无设备的隐藏页面。实机仍需核对两个候选交错、实际系统授权、权限变化、蓝牙恢复、0% 与低电变化。若识别错误、出现声音控制或残留任务，停止使用该入口，回退本次变更并复查原收音路径。无数据迁移。
