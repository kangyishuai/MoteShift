# ADR 0006　默认只开本机前台，界面和原生操作分开

2026-12-19 · 试用中的桌面实现 · 关联 B01、B02、B07、B13、D02、D04、E01、E02、G01、G02、G04、H01、H06、I01

## 取舍

现阶段采用 Rust 主进程和可销毁的系统网页视图。主页以实际设备状态、当前控制电脑和常用操作为主。使用与遥控器布局对应的 13 个位置解释键位。深浅色、字号调整、键盘导航和失焦取消共用一套界面。没有常驻 Python、Node 或本机 HTTP 服务。

选择此路径是为了先跑通行为、生命周期和双端编译，减少重复界面工作。没有把它评定为资源占用最小的方案。仍须按 [T37](../verification/scenarios.md)实测关窗后网页进程回收、空闲负载与首个动作。高开销时重新比较双原生设置或进程隔离方案。

## 信任边界

[前台界面](../../apps/desktop/ui/index.html)仅加载打包资源。导航、子窗口与网页权限默认拒绝。界面经[宿主命令](../../apps/desktop/src/session.rs)访问策略和有限的系统操作。原生调用只在绑定的 UI 线程执行，跨语言接口为有长度上限的 UTF-8 JSON。窗口重建产生新代次，旧视图请求不得复用。只有[原生桥](../../crates/moteshift-platform/src/lib.rs)允许为调用系统组件使用受审查的 unsafe，核心仍禁止 unsafe。

[tao](https://crates.io/crates/tao) 负责窗口及消息循环，采用 Apache-2.0。[wry](https://crates.io/crates/wry) 负责 WebKit / WebView2，[tray-icon](https://crates.io/crates/tray-icon) 负责托盘，[cc](https://crates.io/crates/cc) 仅在构建时使用，均可选 MIT 或 Apache-2.0。版本由 [Cargo.lock](../../Cargo.lock) 固定。构建包记录当前平台依赖版本及附带声明。替换 UI 或原生桥须重跑离线测试、交互回归和双端权限测试。

原生接口拒绝或目标变动时不补发。试验回退用独立 revert PR，不移除用户数据、改动系统映射或替用户恢复旧授权。
