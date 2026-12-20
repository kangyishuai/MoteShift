# ADR 0018 核对指定目录的 DeepSeek Harness 保存记录

2026-12-20 UTC，桌面实验。E06，对应 T20、T24。继承[助手操作边界](0007-assistants.md)与[查询程序的管道约束](0017-claude-status.md)。仅在用户明确配置且逐次确认的本机 ACP 环境中使用。

## 什么算找到

[DeepSeek Harness 的 ACP 文档](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/acp/acp/README.md)说明可以列出已持久化、可恢复的根会话。轻遥只核对指定工作目录中是否存在已登记的会话编号。目录按规范化后的完整字符串逐项比较，编号只在本机比对。缺失、目录别名、多条同号、分页不完整、结果矛盾或异常退出都不能报成功。只有正常收尾且目标仍有效时才能报告未命中。

用户填写的项目名称、窗口标题、时间、列表顺序和主机自报版本都不构成会话身份证明。结果只显示存在与可选更新时间，40 秒内失效。不能推断正在运行、是否待批、是否已入队或收到回执。没有新建、恢复、提交、回答、审批、取消、关闭会话或解冻操作。原任务标记和账目不变。

## 为什么限于已有配置

[官方命令入口](https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/cli/README.md)支持按配置启动，首次使用可能自动初始化。轻遥不代装或重置配置。只接受明确指定的 Node 可执行文件、安装包根目录、已有配置主目录与本次工作目录。检查 [CLI 的包清单](https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/cli/package.json)和原入口，已有配置必须包含一个 `@deepseek-ai/dsh-acp-app`。文件检查与解析使用同一打开对象。再次核对文件身份、大小、修改时间、私密清单与目录身份。清单内其他配置和用户安装的插件仍由用户信任，轻遥不逐一认证。

选择「启动并核对」会启动已指定的程序，使用固定参数 `--profile acp`。只传批准的配置目录、工作目录和必要的环境变量。第三方启动可能加载插件、写入本地状态或联网。限定为普通本机路径，无法识别全部映射盘或网络挂载。不要用不可信目录、插件或程序。首次核对在前台验证路径，命令仅在确认后由工作线程启动。

## 请求与停止

按 [ACP 初始化](https://agentclientprotocol.com/protocol/v1/initialization)核对协议 1、当前支持的 ACP 名称及列表能力。无法确认、要求其他授权或返回未请求的方法就停止，不代答。之后只使用[按工作目录分页](https://agentclientprotocol.com/protocol/v1/session-list)，每次新请求绑定不可复用的随机请求编号，最多四页、每页最多 100 项、输入共 512 KiB，每行最多 160 KiB。页游标重复、非空错误或终止后多出一条消息都拒绝。

查询预算 12 秒。失焦、取消、急停或设置变化会让本次结果失效。关闭本次管道，异常时仅回收自己启动的查询进程，不能保证外部插件已退出，也不能召回已交给程序的工作目录。系统调用自身可能阻塞。按[原生接入](../../crates/moteshift/src/dsh/transport.rs)实现，独立复用已经验证的程序文件与平台读取方法。时间解析启用已锁定的 time 0.3.55（MIT 或 Apache-2.0）的解析功能。无新增第三方版本。

## 验证与回退

自写的[合成宿主](../../crates/moteshift/tests/support/session_list.js)只在空白测试目录运行。覆盖正常翻页、权限请求、重号、无匹配、追加异常、取消与改动程序。未启动真实 DSH 或接触用户会话。仍需核对所用版本、环境、插件影响、权限与真实目录表示。异常时撤销本机配置变量后重启。必要时回退此变更，保留原先登记、窗口和兼容提示。无数据库迁移。

## CI 的程序条件

在 [Linux 检查](https://github.com/kangyishuai/MoteShift/pull/54)中，预装 Node 允许其他用户写入，启动前被拒绝。保留这一限制。Linux 作业单独下载 [Node.js 24.22.3](https://nodejs.org/en/blog/release/v24.22.3) 的官方 x64 压缩包，先验 SHA-256，仅提取一个普通文件至本次作业的私有临时目录。Node 采用 MIT 许可，其组合的第三方组件遵循[随附声明](https://github.com/nodejs/node/blob/v24.22.3/LICENSE)。下载与解压只增加 Linux CI 的时间和流量。没有安装到开发机或打入应用。

Windows 向子程序传递普通绝对路径，启动前再规范化并比对原目标。Rust [规范化路径](https://doc.rust-lang.org/std/fs/fn.canonicalize.html)可能带有扩展前缀，不能直接假定每个外部程序都接受相同写法。
