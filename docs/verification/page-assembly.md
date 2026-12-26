# 工作区页面的内存对照

2026-12-26 UTC，G01、I09、T37。一台 Apple Silicon Mac，macOS 27.0.1，Rust 1.100.1，优化构建。只测普通常驻模式的宿主。网页内容、模拟输入与自检次数都相同。两组都不打开真实工作区、托盘、外设、其他应用、网络服务或全局输入。

**关窗后 30 秒，宿主相对基线的内存增量中位数从 20.13 MiB 降至 16.05 MiB，降低 20.3%。** 每一对中，拼装版的增量都更小。14 次测量的增量都超过了 10 MiB。不能用这项优化判定普通模式达标。

## 样本与范围

以 [1c8cd2b](https://github.com/kangyishuai/MoteShift/commit/1c8cd2ba89c3d9c883af989bd9bda14e4fbebdb8) 的同一份可构建源码为基准。A 是[两次替换](page-original.jsonl)，先复制脚本，再插入样式和脚本。B 是[一次拼装](page-assembled.jsonl)，直接从模板和静态片段生成最终内容。两份程序的 SHA-256 分别为 `64395ed8fd46479a8940a6b648e476c0e988eef058b727deec79f8bd2510996b` 和 `b9d1515f8c94e36f2ccf4479e0c489e9868a154238d398e3067aadbd75317dcb`。

每次用新进程先开关 30 次，静置约 30 秒取样，再做第 31 次完整周期。14 个进程均正常结束。另在本机逐周期核对 312 步合成页面通信，无遗漏。公开的计数文件只含宿主测量，不含页面通信信息。前三对试验分散执行，期间还有其他检查。后四对按 AB、BA、BA、AB 顺序低优先级连续执行，两份程序没有同时运行。

| 试次 | 顺序 | 30 秒增量 A / B，MiB | 对照周期 A / B，毫秒 | 第 31 次 A / B，毫秒 |
|---|---|---:|---:|---:|
| 1 | AB | 22.735 / 17.938 | 749.276 / 766.460 | 544.769 / 777.300 |
| 2 | BA | 16.813 / 15.813 | 518.777 / 568.935 | 550.323 / 560.692 |
| 3 | AB | 20.125 / 16.688 | 564.571 / 548.211 | 545.095 / 530.462 |
| 4 | AB | 22.797 / 16.438 | 531.924 / 541.016 | 533.294 / 531.595 |
| 5 | BA | 20.500 / 15.782 | 536.657 / 534.058 | 544.982 / 542.202 |
| 6 | BA | 19.547 / 16.047 | 542.519 / 538.273 | 554.391 / 554.664 |
| 7 | AB | 18.891 / 15.813 | 532.600 / 531.868 | 524.772 / 541.919 |

周期包含页面打开、自检与关闭。对照周期取每次试验第 2 到第 30 个完整周期的中位数。以下各列先按试次计算，再对该列取中位数。两侧各自计算，CPU 为静置时间内相对单核的均值。

| 样本 | 宿主总占用 MiB | 相对基线 MiB | 对照周期 ms | 第 31 次 ms | 单核 CPU |
|---|---:|---:|---:|---:|---:|
| 全部七对 A | 31.032 | 20.125 | 536.657 | 544.982 | 0.06278% |
| 全部七对 B | 26.782 | 16.047 | 541.016 | 542.202 | 0.06448% |
| 后四对 A | 30.548 | 20.024 | 534.629 | 539.138 | 0.06214% |
| 后四对 B | 26.470 | 15.930 | 536.166 | 542.061 | 0.06332% |

后四对中，30 秒时的增量中位数降低 20.4%。周期耗时有升有降，未观察到稳定的重开提速。只测了宿主进程，未包含网页辅助进程和可见窗口，未复测 Windows 性能，也没有测首键或首句。编译时依赖缓存状态有差异，本表不比较编译时间。完整的 24 小时两轮实机验收仍按 [T37](scenarios.md) 另行安排。

### 如何复算

从仓库根目录运行以下命令。每一行有一个完整试次，包含基线、30 次开关、静置检查点和一次重开。读入原始计数后，先验证每个周期与时间顺序，再计算中位数。Python 输出先列全部试次，再列连续执行的后四次。

```sh
python3 -B - <<'PY'
from pathlib import Path
from statistics import median
from tools import idle_report

for name in ("original", "assembled"):
    path = Path("docs/verification") / ("page-" + name + ".jsonl")
    rows = idle_report.load(path)
    for first in (1, 4):
        samples = []
        for row in rows:
            if row["trial"] < first:
                continue
            data = idle_report.reopen_trial(row["samples"], light=False, seconds=30)
            wait, cycles = data["idle"]["30"], data["reopen"]
            samples.append((wait["private_mib"], wait["delta_mib"],
                            cycles["control_median_ms"], cycles["post_idle_cycle_ms"],
                            wait["single_core_pct"]))
        print(name, first, len(samples), [median(group) for group in zip(*samples)])
PY
```

### 如何复跑

用同一台 Apple Silicon Mac、同一工具链和已有的离线依赖。不要删除现有构建缓存。先把 [1c8cd2b](https://github.com/kangyishuai/MoteShift/commit/1c8cd2ba89c3d9c883af989bd9bda14e4fbebdb8) 中的 `Cargo.lock Cargo.toml apps crates platform rust-toolchain.toml` 用 `git archive` 导到一个干净的临时目录。使用独立的 `CARGO_TARGET_DIR` 和相同的 `MACOSX_DEPLOYMENT_TARGET=14.0`。在临时源码目录中编译，使用同一工作目录运行两份独立副本。两次运行 `cargo build --locked --offline --release --jobs 2 -p moteshift-desktop`，每次把结果复制到新的文件名。第二次只把 `desktop.rs` 从 `let mut script = SCRIPT.to_string();` 到第二次 `.replace` 结束的几行替换为下列写法。

```rust
let (head, body) = HTML.split_once("/*MOTE_STYLE*/").ok_or("页面样式缺失")?;
let (middle, tail) = body.split_once("/*MOTE_APP*/").ok_or("页面代码缺失")?;
let self_test = if testing { concat!("\n", include_str!("../ui/selftest.js")) } else { "" };
let content = [head, CSS, middle, SCRIPT, self_test, tail].concat();
```

在 Mac 上逐个核验本地构建，再按表中顺序单独运行 `nice -n 18 "$program" --cycle-test 30 --reopen`。每次标准输出保存到不同文件，以 `idle_report.reopen_trial` 验证，另核对每次退出成功和完整的页面通信步数。重建时程序摘要可能因路径变化而不同。要比较其他版本，必须在新版本的同一份页面上分别执行两种拼装方法，不跨版本相减。

本次实现将同一拼装表达式放入可测试的函数。检查普通界面和隐藏自检各自的最终 HTML 与原方法逐字节相同，缺少或颠倒占位符时拒绝生成。不改变网络、权限、网页导航规则、缓存策略或启动模式。若现有页面打开异常或用量回升，单独回退这次拼装变更即可。
