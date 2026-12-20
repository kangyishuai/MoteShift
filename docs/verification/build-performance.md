# Rust 开发构建耗时

保留 Rust、稳定工具链、默认增量编译和系统链接器。日常用 `fast` 尽早查错。需要完整调试本项目、无需单步跟进第三方代码时，可以组合使用 `lean` 与 `lean-test`。两者共用 `target/lean`，会多占一份磁盘空间。恢复普通构建和测试只要切回 Cargo 默认命令，无需清理缓存。提交、推送、CI 和发布仍执行完整检查。

## 含编辑器联调的工作区

2026-12-20 UTC，在同一台 Apple Silicon Mac 上固定 [PR 74 的提交](https://github.com/kangyishuai/MoteShift/commit/badfc5f6d8a75074fed0a0bf30a81fbbe1234de3)。它与[合并后的主线](https://github.com/kangyishuai/MoteShift/commit/67ee181e1529ffed291f32e4329ac904ad998015)对应同一个 Git 树 `ee799583c31c6fcfe79e5be4a6ad3f454298402f`。以下只比较这份源码上的两种配置。较早的 124 项测试与这次的 474 项不能直接比较。

Rust 和 Cargo 均为 1.100.1，Node 为 24.22.3，最低部署目标 macOS 14.0。两个构建任务、两个测试线程、两个 Rayon 线程。每轮每组使用独立源码、独立 Cargo 主目录和空编译目录，复制相同的离线包缓存。奇数轮先默认，偶数轮先精简。低优先级顺序执行，保留所有完整轮次。计时不含准备目录和下载。每步以整个 Cargo 子进程的墙钟秒数计，括号内为四次的最小值和最大值。

| 工作负载 | 默认配置 | 精简依赖符号 | 节时率 | 精简更快的轮数 |
|---|---:|---:|---:|---:|
| 干净调试构建 | 78.060（72.595–110.427） | 69.766（45.889–76.355） | +10.62% | 3/4 |
| 无改动重建 | 0.265（0.223–0.460） | 0.190（0.112–0.516） | +28.28% | 3/4 |
| 改核心后重建 | 2.903（2.582–4.103） | 2.122（1.316–2.517） | +26.90% | 4/4 |
| 改桌面后重建 | 1.638（1.489–2.736） | 1.328（0.862–1.732） | +18.97% | 2/4 |
| 首次工作区测试 | 37.278（34.715–47.340） | 32.480（24.066–36.706） | +12.87% | 3/4 |
| 工作区复测 | 11.964（11.542–14.514） | 11.462（10.796–11.985） | +4.20% | 3/4 |
| 核心包复测 | 1.317（1.147–1.915） | 1.200（0.984–1.518） | +8.90% | 2/4 |
| 首次全目标检查 | 48.808（35.026–69.550） | 24.078（15.443–26.174） | +50.67% | 4/4 |
| 全目标复查 | 0.227（0.183–0.309） | 0.251（0.161–0.301） | −10.75% | 3/4 |

节时率是中位数之差除以默认中位数，负数表示更慢。最后一列比较同一轮两次实测的耗时。全目标检查排在两次工作区测试和一次核心测试之后。

| 轮次 | 先构建 | 默认干净构建 | 精简干净构建 |
|---|---|---:|---:|
| 1 | 默认 | 73.145 | 74.540 |
| 2 | 精简 | 72.595 | 45.889 |
| 3 | 默认 | 110.427 | 64.993 |
| 4 | 精简 | 82.974 | 76.355 |

桌面调试可执行文件的中位数为默认 44.52 MiB、精简 39.98 MiB，不含分离符号和依赖目录。这里的精简模式只去掉第三方依赖的调试信息，不能用它调试第三方代码的所有细节。保留项目调试信息和原有增量编译。

本轮干净构建中位数缩短约 8.29 秒，四轮有一轮精简模式较慢。改核心四轮均较快，改桌面各有两轮更快。全目标复查相差约 24 毫秒，精简模式的中位数更慢，逐对计数与中位数差值的方向不一定相同。首次全目标检查中，默认组每轮还需 16 条 `Compiling`，精简组每轮为 0 条，两组均运行 `cargo check --workspace --all-targets --locked --offline`。这个结果依赖步骤顺序。

机器上同时有日常工作，第三轮默认组尤其慢。四轮不足以分离系统负载、文件缓存和温度的影响，早期工作区的部分增量对照方向也相反。默认构建方式不变。若已有默认模式热缓存，切到另一份空目录需要重新编译一次。

工作区前两次测试都运行全部默认功能测试，另测一次核心包。每次为 474、474、63 项通过，均为 0 项忽略。每次核对测试名和状态，保留重名次数。摘要不区分不同测试程序中的同名用例。没有把完整 `check` 计作这 474 项的一部分。每次干净构建各有 164 条 `Compiling`，改核心后为 3 条，改桌面后为 1 条，首次工作区测试为 4 条。计时脚本先改核心再改桌面，以这两次修改后的同一份副本测两次工作区测试。常用命令 `lean-test` 沿用本地并发环境，表中数字只对应本节固定条件。

### 复跑当前工作负载

[逐轮数据](build-current.jsonl)只含构建条件、编译与测试计数、测试摘要、二进制大小和耗时。使用受信任的克隆和已准备好的本次依赖锁对应的包、稳定工具链和 Node。若缺少原始提交，可从公开 PR 单独取回该 Git 对象，不切换工作区。在仓库根目录执行以下命令。需要重新采集时另选空输出文件，保留失败前已完成的轮次。

```sh
set -e
rev=badfc5f6d8a75074fed0a0bf30a81fbbe1234de3
git cat-file -e "$rev^{commit}" 2>/dev/null || git fetch origin refs/pull/74/head
test "$(git rev-parse "$rev^{tree}")" = ee799583c31c6fcfe79e5be4a6ad3f454298402f
test "$(node --version)" = v24.22.3
mkdir -p outputs/bench
file=$(mktemp outputs/bench/current.XXXXXX)
MACOSX_DEPLOYMENT_TARGET=14.0 nice -n 17 python3 -B tools/build_bench.py --revision "$rev" --jobs 2 --modes stock deps --rounds 4 --first 1 > "$file"
python3 -B tools/build_report.py "$file" --rounds 4 --modes stock deps
python3 -B tools/build_report.py docs/verification/build-current.jsonl --rounds 4 --modes stock deps
```

如只想复算，可运行最后一行，不需要 Rust 或 Node。新数据按版本 3 校验。同一比较内不接受混入旧格式、不同的运行环境、相同数量但测试名或状态不同、工作量不同的编辑。旧记录仍可独立复算。切换操作系统、工具链或依赖须另起对照，未在 Windows 和 Linux 做这轮本地计时。

## 早期六种构建配置

2026-12-19 UTC 测量。同一台 Apple Silicon Mac、原生 ARM64、Rust 1.100.1、Cargo 1.100.1。固定项目提交 [b4962b7](https://github.com/kangyishuai/MoteShift/commit/b4962b73288b629393d5eaec23884f5a57c6731a) 和该提交的依赖锁。每轮新建源码副本、Cargo 主目录和空编译目录，离线预装相同的依赖索引、归档和源码。不共享上次测量的编译结果，不清理日常缓存。固定 2 个构建任务、2 个测试线程和 2 个 Rayon 线程，进程以 `nice -n 17` 低优先级运行。六种配置各 4 轮，偶数轮倒序。每个时间是整个 Cargo 子进程的墙钟时间，不含创建实验目录和复制依赖。机器同时有日常工作，样本有波动。保留所有完整轮次，不剔除慢值。

### 默认与可选构建的对照

下表使用秒。括号为四轮最小值至最大值。节时率为「原中位数减候选中位数」除以原中位数，负数表示更慢。`lean` 只去除工作区外依赖的调试信息。这里的候选使用与该命令相同的编译配置，各步骤仍运行相同工作量。

| 工作负载 | 原配置中位数及范围 | 候选中位数及范围 | 节时率 |
|---|---:|---:|---:|
| 空编译目录调试构建 | 86.811（72.657–96.439） | 79.729（72.355–92.878） | +8.16% |
| 无改动重建 | 0.243（0.229–0.276） | 0.292（0.177–0.308） | −19.82% |
| 修改核心后重建 | 1.957（1.737–2.222） | 2.429（1.673–2.946） | −24.13% |
| 修改桌面后重建 | 1.284（1.122–1.794） | 1.459（1.111–1.901） | −13.62% |
| 修改后首次工作区测试 | 12.162（11.040–14.913） | 14.658（11.299–17.303） | −20.53% |
| 缓存已热的工作区测试 | 1.233（0.966–1.626） | 1.328（0.951–1.762） | −7.70% |
| 缓存已热的核心测试 | 0.164（0.101–0.251） | 0.190（0.105–0.276） | −15.71% |
| 上述步骤后首次全目标检查 | 54.046（47.339–56.559） | 23.223（18.566–32.537） | +57.03% |
| 再次全目标检查 | 0.251（0.180–0.331） | 0.276（0.207–0.362） | −9.94% |

逐轮看，空目录构建有一轮候选反而慢 16.24%。首次全目标检查在原配置的每轮还出现 16 个 `Compiling` 步骤，候选组每轮为 0 个，仍有 `Checking` 工作。这与前面步骤的依赖构建复用有关。57.03% 只适用于此测量顺序，不能直接套到 `fast` 命令。

调试可执行文件中位数由 34.41 MiB 减至 30.15 MiB。该口径不含分离的符号和整个构建目录。可选模式在本次空目录和首次检查上有优势，增量重建和多数测试没有加快。多组范围重叠，不能把小幅差异解释成稳定效果。没有用减少测试数量获得提速。每种模式两次工作区测试均通过 124 项，核心测试通过 36 项，忽略项相同。测试数量只对应上述基线提交。

### 各组中位数

| 编号与变化 | 空目录 | 不改源码 | 改核心 | 改桌面 | 首次工作区测试 | 再测 |
|---|---:|---:|---:|---:|---:|---:|
| stock，原配置 | 86.811 | 0.243 | 1.957 | 1.284 | 12.162 | 1.233 |
| deps，仅去依赖符号 | 79.729 | 0.292 | 2.429 | 1.459 | 14.658 | 1.328 |
| line，依赖关闭，项目保留行表 | 79.728 | 0.299 | 2.373 | 1.465 | 13.185 | 1.505 |
| none，全部关闭调试信息 | 76.045 | 0.291 | 2.579 | 1.733 | 12.740 | 1.147 |
| nonincremental，关闭增量 | 84.242 | 0.315 | 7.373 | 4.018 | 13.993 | 1.434 |
| lld，改为工具链自带的 ld64.lld | 85.229 | 0.299 | 2.773 | 1.947 | 18.010 | 1.789 |

- [Cargo 调试配置](https://doc.rust-lang.org/cargo/reference/profiles.html)影响符号和调试体验。完全关闭的空目录中位数最低，但牺牲项目调试信息，增量结果也没有优势。保留原日常配置。`lean` 输出到 `target/lean`，与原配置不混用。
- 去掉增量编译后，核心和桌面重建分别约为原来的 3.77 倍和 3.13 倍。更换链接器也未观察到稳定收益。Windows 链接器、Linux 和其他硬件没有跑这组本地计时。
- [Cranelift 预览后端](https://github.com/rust-lang/rustc_codegen_cranelift)的官方安装方式依赖 nightly。它没有纳入固定稳定版的对照，也没有安装第二条工具链。[Rattle](https://github.com/anthropics/rattle)的编译目标不作为轻遥指标。契约验证的独立结果见[核心状态穷举](model-checks.md)。

## 工作负载和复查

先执行调试构建，无改动重建，给 `draft::Book::contains` 加一处禁止内联标记并重建，再改动一处主窗口标题并重建。两次编辑都发生在一次性的干净副本中。随后执行两次 `cargo test --workspace`、一次 `cargo test -p moteshift-core` 和两次 `cargo check --workspace --all-targets`。各命令均使用 `--locked --offline`。首次全目标检查处于上述顺序中，不能代表单独开新目录做检查的时间。所有编译数、测试数与计时见[脱敏逐轮数据](build-samples.jsonl)。

在有完整历史的受信任克隆中准备好对应的依赖与工具链。使用专门的 Rust 环境时，让 `CARGO_HOME`、`RUSTUP_HOME` 和命令路径指向同一套安装。避免在带有上级 Cargo 配置的目录运行。以下命令按项目根目录执行，输出路径仅用于本机。

```sh
mkdir -p outputs/bench
nice -n 17 python3 -B tools/build_bench.py --jobs 2 --rounds 4 --modes stock deps line none nonincremental lld > outputs/bench/rounds.jsonl
python3 -B tools/build_report.py outputs/bench/rounds.jsonl
python3 -B tools/build_report.py docs/verification/build-samples.jsonl
```

[采样脚本](../../tools/build_bench.py)默认固定为本文的历史提交，只在 Mac 和 Windows 执行桌面工作负载。Windows 使用 `py -3 -X utf8`，省略 `nice`。非 Apple Silicon 采样默认排除 `lld`，相应汇总命令在文件名后追加 `--modes stock deps line none nonincremental`。需要补齐依赖时，在可信的历史检出中另行执行 `cargo fetch --locked`。中断后用 `--first` 和 `--rounds` 只补缺少的编号，将两份文件同时交给[汇总脚本](../../tools/build_report.py)。混合版本、重复轮次、缺组或不同测试数均拒绝比较。

## 单独核对依赖编译缓存

另做四组配对试验。在每一组的专属临时目录内，从空编译目录构建一次，然后仅清理临时工作区四个本地包，再用同一份源码、原配置和相同命令重建。未触碰主项目的任何缓存。直接统计 Cargo 输出，每次首次构建有 149 条 `Compiling`，复用依赖后恰好有 4 条且名称是项目的四个包。注册表下载缓存均已预置，时间不含网络。

| 配对 | 空目录构建 | 保留第三方编译产物 |
|---|---:|---:|
| 1 | 133.210 秒 | 15.335 秒 |
| 2 | 136.958 秒 | 9.258 秒 |
| 3 | 101.228 秒 | 8.755 秒 |
| 4 | 86.884 秒 | 11.582 秒 |
| 中位数 | 117.219 秒 | 10.420 秒 |

本组中位数节时 **91.11%**，这是 Cargo 正常复用本地编译产物的收益。第二次构建还可能受操作系统文件缓存影响。独立试验期间有其他低优先级工程检查，两组空目录基线相差较大，故只在各自试验内部比较。不能将此比例归给新增的配置、首次安装、CI 下载缓存或所有编辑场景。

实际建议是日常保留 `target`，只在工具链、平台或依赖确实不兼容时重建。切换到 `lean` 使用独立目录，增加磁盘开销。持续集成按[官方 Cargo 目录说明](https://doc.rust-lang.org/cargo/guide/cargo-home.html)仅复用索引和依赖归档，仍从源码编译。可按[独立记录](build-cache-samples.jsonl)复算。

```sh
nice -n 17 python3 -B tools/build_bench.py --dependencies > outputs/bench/cache.jsonl
python3 -B tools/build_report.py --dependencies outputs/bench/cache.jsonl
python3 -B tools/build_report.py --dependencies docs/verification/build-cache-samples.jsonl
```

### CI 的单独验证

启用下载缓存后的[首次主线任务](https://github.com/kangyishuai/MoteShift/actions/runs/50512323841)从空缓存开始。随后[同一依赖锁的主线任务](https://github.com/kangyishuai/MoteShift/actions/runs/50513243561)在 macOS、Windows、Linux 都记录了当前键命中且恢复成功。这里只确认索引和归档可复用。两次提交的源码不同，机器也会变化，不比较 CI 总耗时。

### 快速反馈与回退

单独在新增命令的工作区做一次日常体验对照。Rust 部分固定为 [5e972f5](https://github.com/kangyishuai/MoteShift/commit/5e972f5a79abd735d197082a0209ba163c97b7f6)，和上面编译实验的版本不同。两种流程均预热一次，各测四次，奇数轮先完整检查、偶数轮先快速检查。共用已有日常缓存，期间没有编辑源码。保持上面的低优先级与并发，另设 `CARGO_NET_OFFLINE=true`。用 Python `time.perf_counter()` 分别包住 `python3 -B tools/dev.py fast` 和 `python3 -B tools/dev.py check` 子进程，输出写到临时文件。十次均成功。

| 流程 | 第 1 轮 | 第 2 轮 | 第 3 轮 | 第 4 轮 | 中位数 |
|---|---:|---:|---:|---:|---:|
| 日常反馈 | 3.1875 | 3.4471 | 1.9296 | 1.8794 | 2.559 秒 |
| 完整检查 | 21.9363 | 23.7862 | 21.1210 | 14.4612 | 21.529 秒 |

两行的工作量不同。快速流程运行 45 个核心测试，完整流程还运行 Python、其他 Rust 包、文档、回放与桌面自检。只用来估计拿到反馈的等待时间，不换算成编译提速。

`python3 -B tools/dev.py fast` 覆盖格式、工作区全目标检查及核心测试，旨在缩短改动到首个错误的时间。[cargo check](https://doc.rust-lang.org/cargo/commands/cargo-check.html)跳过最终代码生成，不能替代真实链接和运行。`check`、提交要求、推送钩子、CI、打包自检和发版门禁没有缩减。回退时继续用普通 `cargo build --locked` 和完整 `check`，无需清除已有目录。CI 的下载缓存与本机编译产物复用分开，按[工程安全说明](../engineering/security.md)处理。

## 本机实时识别的依赖增量

2026-12-19 UTC，单独测量[实时接入](../decisions/0013-realtime.md)所需的编译成本。沿用同一台 Apple Silicon Mac 和稳定工具链 1.100.1。源码树固定为 [d61397d](https://github.com/kangyishuai/MoteShift/commit/d61397dcce7804f39d6ae0dcf827a503fd3ec544)，候选只换依赖清单和锁文件，尚未加入使用新库的代码。仅构建 `moteshift` 库，调试模式、离线、两路并发、低优先级。每一组从独立的空编译目录开始，使用已缓存的相同注册表。每轮连跑两次。下表为所有完整样本，单位为秒。

| 轮次 | 构建先后 | 原空目录 | 新空目录 | 原无改动 | 新无改动 |
|---|---|---:|---:|---:|---:|
| 1 | 原、新 | 95.34658 | 70.47182 | 0.32773 | 0.19697 |
| 2 | 新、原 | 49.47759 | 55.90732 | 0.20781 | 0.19722 |
| 3 | 新、原 | 62.70591 | 59.46600 | 0.21412 | 0.21391 |
| 4 | 原、新 | 52.41636 | 68.47351 | 0.24532 | 0.24595 |
| 中位数 | | 57.56114 | 63.96976 | 0.22972 | 0.20557 |

空目录构建的中位耗时增加 11.13%。无改动时减少 10.51%，绝对差约 0.024 秒。结果有快有慢，样本范围重叠，不能推断稳定的差距。这里没有测量完整应用的新功能编译成本、运行性能、Windows 或 Linux 的用时。没有改变日常构建参数。移除该依赖需同时回退本次实时接入改动。

可在完整历史的可信克隆根目录执行以下脚本。候选取首次增加实时接入文件的提交。预先备好两套锁文件所需的依赖。脚本只清理自己创建的临时目录。

```sh
nice -n 18 python3 -B - <<'BENCH'
import json, os, pathlib, subprocess, tempfile, time

base = "d61397dcce7804f39d6ae0dcf827a503fd3ec544"
entry = "crates/moteshift/src/services/realtime.rs"
def git(*args):
    return subprocess.check_output(["git", *args])
dep = git("log", "--diff-filter=A", "--format=%H", "--", entry).decode().splitlines()[-1]
env = dict(os.environ, CARGO_BUILD_JOBS="2", CARGO_NET_OFFLINE="true", MACOSX_DEPLOYMENT_TARGET="14.0")
for key in ("RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "CARGO_ENCODED_RUSTFLAGS"):
    env.pop(key, None)
command = ["cargo", "build", "--offline", "--locked", "-j", "2", "-p", "moteshift", "--lib"]
with tempfile.TemporaryDirectory() as work:
    root = pathlib.Path(work)
    archive = git("archive", "--format=tar", base)
    for name in ("base", "dep"):
        (root / name).mkdir()
        subprocess.run(["tar", "-xf", "-"], input=archive, cwd=root / name, check=True)
    for f in ("Cargo.lock", "crates/moteshift/Cargo.toml"):
        (root / "dep" / f).write_bytes(git("show", dep + ":" + f))
    for i, name in enumerate(("base", "dep", "dep", "base", "dep", "base", "base", "dep")):
        while os.getloadavg()[0] > 10:
            time.sleep(12)
        with tempfile.TemporaryDirectory(dir=root) as target, (root / "build.log").open("wb") as log:
            env["CARGO_TARGET_DIR"] = target
            row = dict(round=i // 2 + 1, kind=name)
            for item in ("clean", "unchanged"):
                start = time.perf_counter()
                subprocess.run(command, cwd=root / name, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
                row[item] = round(time.perf_counter() - start, 5)
            print(json.dumps(row), flush=True)
BENCH
```
