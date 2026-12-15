# kubeterm

在 Windows Server 上管理多个 kubectl 会话的桌面客户端：单窗口、标签页、可拆窗格，每个标签带着明确的集群身份。

## 当前状态

设计已确认，实现尚未开始。可行性验证（spike）正在进行：

| | 检查 | 状态 |
|---|---|---|
| P1 | `alacritty_terminal` 把 kubectl 字节流解析成可渲染的单元格网格 | 已通过（5 个断言） |
| P2 | winpty 在目标机器上给出真 TTY，并注入 `KUBECONFIG` | 已通过（Server 2016 build 14393 + CI 的 windows-2022） |
| P3 | RDP 会话下的渲染性能 | 已通过（CPU 光栅 + 终端画布，60fps 刷屏 CPU 43%） |

先读 **[docs/design.md](docs/design.md)**：17 条已确认决策、三条 seam、机制与风险。验证方法与判据在 **[spike/SPIKE.md](spike/SPIKE.md)**。

## 目录

```
docs/design.md            设计基线（决策、架构、机制、风险）
spike/                    可行性验证
  src/main.rs             P1：VT 解析 → 单元格网格，含 5 个测试
  src/winpty.rs           P2：winpty 客户端（仅 Windows，运行期加载 DLL）
  src/bin/winpty_probe.rs P2：自检探针，用 winpty 启动自己并检查 TTY
  SPIKE.md                三项检查的判据与运行步骤
.github/workflows/ci.yml  Windows 上构建并跑 P1/P2
```

## 本地跑 P1

```sh
cd spike
cargo test --bin term-probe
cargo run  --bin term-probe
```

## 关键约束

- 目标机器是 Windows Server 2016，**没有 ConPTY**，PTY 只能走 winpty。
- 因此 Windows 侧的 pty 是自写的，`alacritty_terminal` 不提供。
- 依赖许可：winpty（MIT）、BusyBox（GPLv2，分发时随附源码与许可）、alacritty_terminal（Apache-2.0/MIT）。
