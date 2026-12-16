# kubeterm

在 Windows Server 上管理多个 kubectl 会话的桌面客户端：多窗口、标签页、可拆窗格，每个标签带着明确的集群身份。

## 当前状态

产品骨架已可运行；多窗口与 Chrome 式拖标签已在 Server 2016 RDP 实测通过。可行性验证（spike）全部通过：

| | 检查 | 状态 |
|---|---|---|
| P1 | `alacritty_terminal` 把 kubectl 字节流解析成可渲染的单元格网格 | 已通过（5 个断言） |
| P2 | winpty 在目标机器上给出真 TTY，并注入 `KUBECONFIG` | 已通过（Server 2016 build 14393 + CI 的 windows-2022） |
| P3 | RDP 会话下的渲染性能 | 已通过（CPU 光栅 + 终端画布，60fps 刷屏 CPU 43%） |

先读 **[docs/HANDOVER.md](docs/HANDOVER.md)**（最简状态与下一步），再读 **[docs/design.md](docs/design.md)**（已确认决策、seam、机制与风险）；验证方法与判据在 **[spike/SPIKE.md](spike/SPIKE.md)**。

## 目录

```
docs/design.md            设计基线（决策、架构、机制、风险）
docs/ui/                  极简 Paper 版 UI 参考稿、设计说明与当前实现对照
src/                      产品骨架
  main.rs                 事件循环（winit + egui-winit + softbuffer）、多窗口与拖标签编排
  window.rs               单个窗口：tab 列表、分屏布局、UI、canvas、对话、输入
  drag.rs                 拖标签命中判定（纯函数 + 单测）
  pointer.rs              Windows 全局光标/按键轮询（跨窗口拖拽）
  layout.rs               分屏布局树：拆分/关闭/分隔线比例/焦点邻居/滚动条几何（纯函数 + 单测）
  clipboard.rs            Win32 剪贴板（复制选区 / 粘贴）
  single.rs               Windows 命名管道单实例 IPC（activate / --open）
  canvas.rs               终端画布（fontdue 字形缓存，网格自己画）
  term.rs                 终端模型（alacritty_terminal 包一层）
  pty/mod.rs, pty/winpty.rs  PTY 接缝 + Windows 后端（2016 必须走 winpty）
  config.rs               .kubeterm 布局（连接/布局持久化/字体/镜像）、派生 kubeconfig、kubectl 版本与下载
  session.rs              会话：pty + 终端 + IO 线程（本地 / 集群 / 日志）
  logs.rs                 日志跟随：pod → selector，重建后继续
assets/                   内嵌字体 Noto Sans Mono CJK SC（SIL OFL 1.1）与许可
spike/                    可行性验证（P1 VT、P2 winpty、P3 渲染）
CI                        probe / checks / product 三个 job
```

## 运行

CI 的 `product` job 会打出 `dist/kubeterm.zip`：`kubeterm.exe`、`winpty.dll`、`winpty-agent.exe`、`bin/busybox.exe`、`bin/kubectl/<version>/kubectl.exe`、`bin/tools/`。解压到任意目录，直接运行 `kubeterm.exe`（不写注册表、不需要管理员）。

集群连接放在 `%USERPROFILE%\.kubeterm\clusters\<slug>\`：

```
connection.toml      name = "生产 A" / context = "prod" / namespace = "default" / kubectl = "1.34"
kubeconfig.yaml      该集群的 kubeconfig（原文件）
```

`.session-<pid>.yaml` 由程序在会话启动时派生（钉住 context/namespace），可删除。

其他配置文件：

```
%USERPROFILE%\.kubeterm\config.toml     default_kubectl / theme / font = 字体路径 / kubectl_mirror
%USERPROFILE%\.kubeterm\schemes\*.xresources  自定义配色（可选，Xresources 格式）
%USERPROFILE%\.kubeterm\layout.toml     上次窗口/tab/分屏结构（重启恢复新 shell）
```

再次启动会通过命名管道交给已运行实例；`kubeterm.exe --open <slug>` 可在已有实例里打开指定连接。

快捷键：`Ctrl+Shift+T` 本地标签、`Ctrl+Shift+W` 关标签、`Ctrl+Shift+D/E` 左右/上下分屏、`Ctrl+Shift+Q` 关 pane、`Ctrl+Shift+方向键` 切换焦点 pane、`Ctrl+Shift+C/V` 复制/粘贴、`Ctrl+Tab` 切标签；鼠标拖动选区、双击选词、三击选行、拖动分隔线与滚动条。`日志` 对话框可从 pod 列表选择目标。

## 本地跑 P1

```sh
cd spike
cargo test --bin term-probe
cargo run  --bin term-probe
```

## 测试

- CI：`probe`（探针 P2）、`checks`（fmt + 测试）、`product`（构建 + `--smoke` + 绿包）。
- 本机：`cargo test`（配置/日志/调色板/拖拽命中/分屏布局/选择与滚动条/选词选行/布局持久化/按键编码/主题与像素/命令面板过滤，72 个测试，不需要 Windows）。`KUBETERM_UI_PREVIEW=1 cargo test preview::render_ui_preview_when_asked` 可以把界面无窗口渲染成 `target/ui-preview/*.ppm` 设计稿（headless egui 软件光栅）。
- 服务器：`kubeterm.exe --smoke` 验证 winpty + BusyBox + 终端模型的产品路径；GUI 要在 RDP 会话里看。

## 在 Server 2016 上验证过（2026-12-15）

- `--smoke`：winpty + BusyBox + 终端模型，WinRM 的 session 0 里跑通。
- GUI：窗口、tab 栏、终端画布、键盘输入（含空格）、`导入`/`日志`/`+` 对话框、中文字体。
- 集群 tab：`demo · kube-system`，`echo $KUBECONFIG` 得到派生文件，`cat` 出来 `current-context: demo-ctx`、`namespace: kube-system` 已生效、相对证书路径保留。
- 截图在测试时由 RDP 会话里抓取（`%TEMP%\shot.png`）。

已支持分屏（`Ctrl+Shift+D` 左右、`Ctrl+Shift+E` 上下、`Ctrl+Shift+Q` 关 pane、`Ctrl+Shift+方向键` 切焦点），鼠标选区（双击选词、三击选行）、`Ctrl+Shift+C` 复制、`Ctrl+Shift+V` 粘贴和每 pane 的滚动条；新增日志 pod 选择器、每 pane 状态栏与 tab 颜色条、内嵌 CJK 等宽字体、布局持久化、单实例 IPC、kubectl 版本设置/下载和 xterm 按键编码。还没做的：真实集群 `exec -it`/vim 与 resize 重绘、不同 DPI 缩放实测；多窗口拖标签已在 Server 2016 RDP 实测（100% 缩放），其他 DPI 缩放待测。

## 关键约束

- 目标机器是 Windows Server 2016，**没有 ConPTY**，PTY 只能走 winpty。
- 因此 Windows 侧的 pty 是自写的，`alacritty_terminal` 不提供。
- 依赖许可：winpty（MIT）、BusyBox（GPLv2，分发时随附源码与许可）、alacritty_terminal（Apache-2.0/MIT）、Noto Sans Mono CJK SC（SIL OFL 1.1，见 `assets/OFL-NotoSansMonoCJK.txt`）。
