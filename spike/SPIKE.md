# 可行性 spike

目的只有一个：**在写 PRD 和目录结构之前，确认三件事里至少有两件不是纸上设计。**

| 编号 | 问题 | 现状 |
|---|---|---|
| P1 | `alacritty_terminal` 能不能把 kubectl 那种字节流解析成可渲染的单元格网格（含颜色、宽字符、滚动） | ✅ 已在本机（macOS）跑通，5 个断言全绿 |
| P2 | winpty 能不能在 Server 2016 上给子进程一个真 TTY，并注入我们的 `KUBECONFIG` | ✅ 已在目标机（build 14393，session 0）跑通；CI 的 windows-2022 也绿 |
| P3 | egui 在 RDP 会话里刷新一个满屏滚动的终端够不够快 | ✅ 通过（自写窗口循环 + 终端画布 + 按行滚动；60fps 刷屏 CPU 43%） |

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

## P2：winpty 给出真 TTY（已在 Server 2016 上通过）

**结论：成立。** 在 `Windows Server 2016 Datacenter build 14393` 上，通过 WinRM 的 **session 0**（非交互、无桌面）里运行探针，子进程拿到真控制台，环境注入与中文都正确：

```
[0mstdin_is_console=true mode=0x01f7 size=100x30 kubeconfig=C:\kubeterm\clusters\prod\kubeconfig.yaml[0K[?25l
colors=[32mgreen[0m cn=中文[0K
[0K[?25h
exit=Some(0)
exit-code=0
```

四件事同时被证实：`GetConsoleMode` 成功（`kubectl exec -it` 的前提）、初始尺寸 100×30 传到子进程、`KUBECONFIG` 按我们的值注入、UTF-8 中文与 ANSI 颜色原样穿过管道。连 `[?25l` / `[?25h` 这种控制序列都在，说明 winpty 给的是完整的 escape 流，不是被压平的文本。

**先决条件（产品必须处理）**：这台干净的 2016 没有 VC++ 运行库，默认 MSVC 构建的 exe 在 `main` 之前就以 `0xC0000135`（`STATUS_DLL_NOT_FOUND`）退出。装了 `vc_redist.x64.exe` 之后才跑起来。所以绿色包必须 **`-C target-feature=+crt-static`** 静态链接 CRT（CI 已改），不能指望目标机上有运行库。

**下面是这次排查踩到的四个坑，都值得记住，因为每一个都不报错、只表现为"什么都没有"。**

1. **读管道读到 EOF 会永久挂起。** winpty 在子进程退出后不关闭 conout，于是阻塞读永远不返回：窗口亮着、一个字没有，CI 的 job 也一直不结束。改成 `PeekNamedPipe` 轮询 + `WaitForSingleObject(0)` 查子进程 + 超时。
2. **子进程打印完立刻退出，最后一帧不会被转出。** winpty 按自己的节拍把隐藏控制台翻成转义序列，子进程在同一毫秒里打印并退出，画面就留在控制台里没出来。探针让子进程多停 1 秒；真实会话持续产生输出，不受影响，但这条解释了"看到窗口却没有输出"。
3. **环境块是替换而不是合并。** 只给 `KUBECONFIG` 会把 `SystemRoot`、`PATH` 一起抹掉，子进程会以 0 退出却什么都不做。必须"继承父进程环境 + 覆盖指定键"——这也正是产品要的行为。
4. **`0xC0000135` 不是我们的 bug，是运行库。** 见上。

### 复现步骤（服务器上）

```bat
cd C:\kubeterm-spike
.\winpty_probe.exe
```

产物来自 CI 的 `winpty-probe` artifact，或 `git fetch origin probe-bin`（CI 把 exe 推在 `probe-bin` 分支上）。目录里需要 `winpty.dll` 与 `winpty-agent.exe`（x64，MIT，来自 [rprichard/winpty](https://github.com/rprichard/winpty)）。

### 仍然没有验证的

- 全屏交互程序（`vim`、`less`、`kubectl edit`）在 winpty 下的表现——探针只证明了"字节流 + 控制台"这条链路。
- 真实集群上的 `kubectl exec -it` 交互与 `resize` 重绘。

## 历史：P2 的原始判据（保留）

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

## P3：RDP 下的渲染

### 结果一：GPU 两条路都不通（Server 2016 over RDP）

在 2016 的 RDP 会话里跑 `render_probe.exe`，两种后端都开不出窗口：

```
backend   : wgpu
verdict: FAIL (window did not open: WGPU error: No suitable graphics adapter found;
         dx12 found no adapters, gl found no adapters)

backend   : glow
verdict: FAIL (window did not open: egui_glow: OpenGL: egui_glow requires opengl 2.0+. )
```

即：**这台机器（2016 + RDP）没有 D3D12 适配器，连 WARP 都枚举不到；OpenGL 只有 1.1**。GPU 渲染在这类目标机上不可用，不是配置问题。

（报告写在 RDP 会话自己的 `%TEMP%` 里：`C:\Users\<user>\AppData\Local\Temp\2\`，不是 WinRM 会话看到的那个 `Temp`。）

### 结果二：转 CPU 光栅

现有候选：

| 方案 | 许可 | egui | 说明 |
|---|---|---|---|
| `egui_software_backend` 0.0.3 | MIT OR Apache-2.0 | 0.34 | 原版，自带 winit 运行器，直接可用 |
| `softwin` 0.1.0 | 胶水层 AGPL-3.0-only，光栅器 MIT/Apache | 0.37 | 针对 RDP 调过，有 `SOFTWIN_BENCH`；**窗口胶水是 AGPL，不能直接依赖** |
| 自写光栅 | 自有 | 任意 | 从 `softwin/src/soft`（MIT 溯源）改，窗口层自己写 |

用 `egui_software_backend` 做了 CPU 版探针（`spike/cpu-probe`，独立 crate，钉 egui 0.34），阶段与判据与 GPU 版完全一致，输出 `%TEMP%\kubeterm-render-probe-cpu.txt`。

### CPU 光栅的三轮测量（2016 RDP，1280×800，13px 等宽，终端画布）

**第一轮：后端自带的窗口循环。** wgpu/glow 都不通之后用 `egui_software_backend` 0.0.3 自带 runner，帧时间达标但 CPU 每段 99%——它收到 `request_repaint_after` 后核对 pass 号就立刻 `request_redraw()`，没等 deadline，idle 也跑 121fps。

**第二轮：自己写窗口循环。** 换成 winit + egui-winit + softbuffer，按 `FullOutput.repaint_delay` 设 `WaitUntil`，修了三个坑：

- Windows 默认计时器粒度 15.6ms（请求 16ms 得到 31ms、请求 33ms 得到 62ms）→ `timeBeginPeriod(1)`；
- 下一帧从"画完之后"起算，把渲染成本叠进了间隔（30fps 变 19fps）→ 从本帧开始算；
- 判据错把帧间隔当帧成本（限帧阶段 34ms 就是节拍本身）→ 改看每帧三段成本之和。

结果：idle 3%，但 flood 仍是 99% CPU——**满屏重绘 17–20ms，几乎全是光栅器 + Present**（layout 0.1ms、egui pass 1.3ms 可以忽略）。光栅器的 tile cache 救不了：滚动时每行 y 坐标都变，所有 tile 都变。

**第三轮：终端自己的画布。** 终端不再经过 egui 绘制网格：自己维护一块 `width×height` 的像素画布，新行到来时 `copy_within` 上移一行、只对底部新行用 fontdue 光栅（字形按字符缓存），然后整块画布 blit 到窗口。

```
phase    frames   p50    p95    p99    cpu   每帧成本: layout / ui / raster
idle         12  501.0                                  2%
typing      294   16.7   17.7   18.5    41%      0.0 / 0.1 / 7.0 ms
flood60     280   17.6   18.6   18.8    43%      0.9 / 0.1 / 7.1 ms
flood30     144   34.3   35.4   36.1    24%      0.9 / 0.1 / 7.2 ms
verdict: PASS
```

**结论：**

- 每帧成本从 18ms 降到 **7ms**：文字排版 0.9ms（只画新进入的一行），其余是整窗 blit（memcpy）+ GDI present。这 7ms 是新的地板，还能再降（只 blit 脏矩形、避免整窗 present），但不是必要。
- **60fps 满屏刷屏 CPU 43%**（< 50% 的判据），30fps 24%，idle 2%，**全部达标**。
- 终端网格脱离 egui 是架构性的决定：终端本来就要自己管滚动、选中、光标，egui 继续管标签栏/设置等外围 UI。
- P1（VT 解析）、P2（winpty 真 TTY）、P3（渲染）**全部通过**。

**仍然没有验证的（实现期首批要碰）：**

- 多窗口与 Chrome 式拖标签（现在的循环是单窗口；拖拽判定要自己做）。
- 真实 `kubectl exec -it` / vim 在 winpty 下的交互与 resize 重绘。
- 中文等宽字体的 2:1 对齐（现在探针用的是 egui 自带 Hack，只覆盖 ASCII；产品要内嵌 CJK 等宽字体子集）。

## 结论怎么用

三项都过了：**可以进入 PRD 与目录结构**。

- P1 过 → VT 解析直接用 `alacritty_terminal`，渲染读取单元格网格。
- P2 过 → 2016 上用 winpty 后端，2019+ 自动走 ConPTY。
- P3 过 → CPU 光栅 + 终端画布；有 GPU 的机器以后可挂 wgpu（同一套 egui/网格，渲染器可换）。

第一批实现要按顺序碰的三件事：winpty 后端补全（含 `exec -it`/resize 实测）、窗口循环移植成产品骨架（含多窗口/拖标签）、终端画布接入真实 `alacritty_terminal` 网格（现在是探针的合成文本）。
