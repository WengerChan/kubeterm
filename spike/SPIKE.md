# 可行性 spike

目的只有一个：**在写 PRD 和目录结构之前，确认三件事里至少有两件不是纸上设计。**

| 编号 | 问题 | 现状 |
|---|---|---|
| P1 | `alacritty_terminal` 能不能把 kubectl 那种字节流解析成可渲染的单元格网格（含颜色、宽字符、滚动） | ✅ 已在本机（macOS）跑通，5 个断言全绿 |
| P2 | winpty 能不能在 Server 2016 上给子进程一个真 TTY，并注入我们的 `KUBECONFIG` | ⚠️ 代码写完、MSVC 目标类型检查通过，**尚未在 2016 上运行** |
| P3 | egui 在 RDP 会话里刷新一个满屏滚动的终端够不够快 | ❌ 未开始，必须在真机上测 |

P2 和 P3 都需要那台服务器，这正是这份文档的作用：把"要跑什么、看到什么算过"写死，避免在实现期才发现地基不对。

---

## P1：VT 解析与网格（已通过）

代码：`spike/src/main.rs`。它把一段仿真的 kubectl 输出喂给终端（SGR 颜色、含中文的表格、超长行折行、足够多行把 banner 挤进回滚区、以及一次光标定位覆写），然后打印可见网格、带颜色的单元格、回滚偏移。

```
--- visible grid (80x24) ---
filler-09                  1/1     Running   1m
...
overwritten                1/1     Running   1m
...
a line long enough to wrap past the eighty column edge of this terminal, twice o
ver, ok

--- scrollback: 15 lines up, then back to the tail ---
display_offset = 15
  |
  | NAME                          READY   STATUS    AGE
  | web-7d9c8f5b6-4xk2p          1/1     Running   3d
  | web-7d9c8f5b6-q8mzn          0/1     Pending   12m
  | job-zh-5f8b9                 1/1     Running   2h
  | 中文名称-测试-01             1/1     Running   9m
display_offset = 0 (tail)

--- attributed cells (first 12) ---
line 03 col 00 'o' fg=Named(Red) bg=Named(Background) flags=Flags(0x0)
...
line 21 col 79 'o' fg=Named(Foreground) bg=Named(Background) flags=Flags(WRAPLINE)
```

运行：

```sh
cd spike
export RUSTUP_HOME=$PWD/../.rustup CARGO_HOME=$PWD/../.cargo   # 本机把工具链放在仓库里
../.cargo/bin/cargo test --bin term-probe                      # 5 passed
../.cargo/bin/cargo run  --bin term-probe
```

通过的 5 个断言：宽字符占两列（第二列是 spacer）、SGR 颜色以数据形式到达单元格、超长行在视口内折行、超出视口的行进入回滚区、光标定位覆写原位。

**两个踩到的坑（写进实现备忘，别踩第二次）**

1. 渲染必须走 `grid.display_iter()`。直接 `grid[Line(i)]` 取行，滚动时永远画出尾巴——`display_offset` 被完全忽略。第一版就是这么错的，看不出异常，因为 offset=0 时两种写法结果相同。
2. 一行是按**列**排版的，不是按字符。宽字符占两列，用 `chars().count()` 算补齐会每个中文字符漂一列——表格里的中文名会歪。

---

## P2：winpty 给出真 TTY（待在那台服务器上跑）

代码：`spike/src/winpty.rs`（winpty 客户端）+ `spike/src/bin/winpty_probe.rs`（探针）。

探针不依赖集群：它用 winpty 启动**它自己**，子进程里查 `GetConsoleMode(STD_INPUT_HANDLE)`——这正是 `kubectl` 决定能否分配 TTY 时问的问题——并打印 `KUBECONFIG`、中文、以及一段带颜色的文本。

### 准备（三样东西放同一目录）

| 文件 | 来源 | 许可 |
|---|---|---|
| `winpty.dll`、`winpty-agent.exe`（x64） | [rprichard/winpty](https://github.com/rprichard/winpty) releases | MIT |
| `busybox.exe`（x64） | BusyBox-w32 | GPLv2（随包附源码与许可） |
| `winpty_probe.exe` | 构建产物，见下 | — |

### 构建

本机（macOS）只能类型检查，链接不了 MSVC：

```sh
cd spike
cargo check --target x86_64-pc-windows-msvc --bin winpty_probe   # ✅ 已通过
```

出 exe 有两条路，选其一：

- **CI**（与 D17 一致）：GitHub Actions `windows-latest` 上 `cargo build --release --bin winpty_probe`，产物下载下来。
- **本地**：Windows 机器装 Rust + VS Build Tools（C++ 工作负载），`cargo build --release --bin winpty_probe`。

### 运行与判据

```bat
cd C:\kubeterm-spike
.\winpty_probe.exe
```

期望输出（形状）：

```
exit=Some(0)
stdin_is_console=1 mode=0x0007 size=100x30 kubeconfig=C:\kubeterm\clusters\prod\kubeconfig.yaml
colors=green cn=中文
```

判据，三条全过才算 P2 通过：

1. `stdin_is_console=1` —— 真 TTY 到手，`kubectl exec -it` 的前提成立；
2. `size=100x30` —— 尺寸传递正确（后面窗口 resize 要靠它）；
3. `kubeconfig=...` 与我们注入的一致，且 `中文` 没有乱码 —— 环境注入与 UTF-8 都通。

失败时的排查顺序：`winpty.dll` 位数是否 x64 → 三个文件是否同目录 → 2016 上是否缺 VC++ 运行库 → 是否被安全软件拦了 `winpty-agent.exe`。

### 已知未验证点

- 探针只证明"能起、能读、能注环境"。**没有**证明全屏程序（vim、less、`kubectl edit`）在 winpty 下的表现。
- winpty 的输出是"代理把控制台画面翻译成转义序列"，不是纯粹的 pty 字节流。终端里 `kubectl exec -it` 的交互延迟、以及 `resize` 后重绘的正确性，都要在真机上用一次 `exec -it` + `vim` 手工确认。

---

## P3：RDP 下的渲染（未开始）

这一项不能用单元测试代替，必须在 RDP 会话里量。

候选渲染后端：

| 后端 | 在 2016 + RDP 下的预期 | 备注 |
|---|---|---|
| wgpu → D3D12 WARP（软件光栅） | 能用，但每帧成本高 | 2016 有 D3D12 运行时，没有 GPU 直通时走 WARP |
| glow → OpenGL | 大概率只有 1.1，不可用 | RDP 默认不提供现代 OpenGL |
| egui 网格 + 自写 CPU 光栅（tiny-skia） | 最稳，可控 | 需自己写字形缓存与脏区重绘 |

建议的测法：一个 80×24 的窗口里持续 `cat` 一个 200KB 文件（或 `yes` 限速），用 `(Get-Date)` 包住 30 秒，观察窗口是否跟得上、CPU 占用多少；同时记录 RDP 带宽。判据：**滚动时输入不卡、CPU 单核不超过 50%**。达不到就退回 CPU 光栅。

---

## 结论怎么用

- P2 不过：切到"启动 conhost 窗口"的退路，客户端退回连接管理器（设计文档第 8 节已列）。
- P3 不过：换 CPU 光栅，UI 代码不用改（渲染器本来就在 term 之后）。
- 两项都过：才进入 PRD 与目录结构；那时再谈实现顺序。
