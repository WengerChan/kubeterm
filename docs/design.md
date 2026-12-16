# kubeterm 设计（v0）

> 状态：设计已确认（2026-12-14），实现前的基线文档。可行性尚未全过，见 `spike/SPIKE.md`。
> 目标读者：三个月后的自己。每一节都回答"为什么"，而不只是"是什么"。

## 1. 一句话

在 Windows Server 2016 的 RDP 桌面里，用一个原生 Windows 程序管理多个 kubectl 会话：单窗口、标签页、可拆窗格，每个标签带着明确的集群身份，像 SSH 客户端一样多开。

## 2. 非目标

- 不做 GUI 资源浏览器（资源树、详情面板、表单化变更）。v1 的界面是终端。
- 不做写操作保护（dry-run、二次确认）。终端里能敲什么就执行什么，边界在 RBAC，不在客户端。
- 不做服务端、账号体系、多租户、审计。客户端是单机工具。
- 不自己实现 Kubernetes API 客户端。所有与集群的交互都经过用户可见的 `kubectl` 子进程。

## 3. 运行环境的事实（已核实）

| 事实 | 影响 |
|---|---|
| Windows Server 2016 没有 ConPTY（1809 起才有） | 内嵌终端必须走 winpty；`exec -it` / `edit` 需要真 TTY |
| `alacritty_terminal` 只通过 ConPTY 创建 pty | Windows 侧 pty 必须自己接 winpty |
| `node-pty` 已移除 winpty 支持，要求 1809+ | Electron 那条"现成终端组件"的路走不通 |
| motty 的本地终端要求 Win10 1809+，只带 ConPTY 后端 | 可借鉴其 VT 模拟器与后端抽象，但 PTY 部分帮不上忙 |
| WebView2 支持 Server 2016，109 是支持 2012/2012R2 的最后一版 | 若将来加 WebView2 界面，需内嵌固定版本；本设计不用 |
| kubectl 是单文件静态二进制 | 可按连接锁定版本，直接放进配置目录 |
| 干净的 Server 2016 没有 VC++ 运行库，Rust MSVC 默认动态链接 `vcruntime140.dll` | exe 在 `main` 之前就以 `0xC0000135` 退出；必须静态链接 CRT |
| winpty 在 session 0（WinRM、无桌面）里也能给出真控制台 | 已验证；不要求交互式桌面即可跑测试 |

## 4. 已确认的决策

| # | 决策 | 理由 | 代价 |
|---|---|---|---|
| D1 | 程序跑在跳板机（Server 2016）上，RDP 桌面内使用 | kubeconfig、凭据插件、集群网络可达性都在那台机器上 | 受 2016 限制（无 ConPTY、旧 WebView2） |
| D2 | Rust + `alacritty_terminal` + **终端画布 + CPU 光栅**：终端网格自己画（fontdue 字形缓存、滚动只 memmove），egui 管外围 UI；窗口循环自写（winit + egui-winit + softbuffer）；有 GPU 的机器以后可换 wgpu | Server 2016 + RDP 上 dx12 枚举不到适配器、OpenGL 只有 1.1（P3 实测） | 自己维护窗口层与渲染；`softwin` 的胶水是 AGPL 不能依赖；单窗口多标签/拖标签要自己做 |
| D3 | 终端是我们自己的；只注入 `KUBECONFIG`，不执行用户脚本 | 会话身份由程序保证，不依赖机器上的 shell 配置 | 用户原有别名/PS1 失效（由其本人接受） |
| D4 | 一律内置 BusyBox ash，不探测 Git Bash | 行为在所有机器上一致，"宁可统一也不要意外" | shell 是 POSIX sh：无数组、无 `[[ ]]`、`source` 用 `.` |
| D5 | `tools/` 目录排在 PATH 最前，可自行丢入 `jq.exe` 等 | 扩展工具不改配置 | 需要文档说明 PATH 顺序 |
| D6 | 单进程、单主窗口 + 标签 + 可拆窗格；标签可拖到其他窗口 | 用户要的是 Chrome 式拖标签 | egui 无跨窗口拖放，需自己做命中判定 |
| D7 | 只允许单实例；再次启动交给已有实例 | 配置目录只被一个进程写 | 需要 IPC（命名管道）做"打开新标签" |
| D8 | 程序自管 `.kubeterm/`，不扫描系统目录 | 配置即数据，可版本化 | 用户需导入 kubeconfig |
| D9 | 整个配置目录（含 kubeconfig 凭据）进私有 git | 用户明确选择"靠私有仓库保护" | 仓库读权限 = 集群凭据；后续可用逐连接开关收紧 |
| D10 | kubectl：内置默认版本，连接配置时逐条选版本；程序识别版本；可下载到 `bin/` | 多集群版本跨度 2–3 个 minor | 需版本清单与下载逻辑 |
| D11 | v1 = 终端 + 一键日志 pane + 本地 shell tab | 日志是日常入口，终端是主要工作区 | 不做资源树/转发面板 |
| D12 | 日志 pane 跟一个 pod，记住其 workload selector，重建后自动续 | 滚动更新时不断流 | 需要解析 pod 的 owner/selector，不是纯终端功能 |
| D13 | 重启恢复布局，不保留进程与滚动历史 | 与 Windows Terminal 一致，避免"恢复一堆死会话" | 需要把 tab/pane 结构与连接存成纯文本 |
| D14 | 内嵌一份等宽 CJK 字体，允许用户换 | 中英严格 2:1，`kubectl` 表格不歪 | 包体 +10–20MB |
| D15 | 键位照 motty：模糊键归终端（无选中时 `Ctrl+C` 给前台进程，`Ctrl+W` 当词删除，`Ctrl+V` 在 vim 里是块选择），应用只在终端无意义的键上接管 | 复用已被验证的仲裁规则，避免和 shell 抢键 | 需要一套"谁拥有这个键"的判定层 |
| D16 | 身份显示：tab 标题 = 连接名 + namespace；tab 左侧颜色条；每个 pane 底部一行状态栏（连接 · context · ns · 版本） | 直接回应"不确定对着哪个集群" | 每行终端少一行高度；底部条要考虑任务栏遮挡（窗口按工作区夹位置） |
| D17 | CI（Windows）出绿色 zip，解压即用，不写注册表、不需要管理员 | 跳板机上通常没有安装权限 | 无自动更新、无签名（v1） |
| D18 | 发布构建一律 `-C target-feature=+crt-static`（静态链接 CRT） | 目标机上没有 VC++ 运行库，动态链接的 exe 直接 `0xC0000135` | 包体略大；换编译器或升级 Rust 时要确认该目标仍支持静态 CRT |
| D19 | 一个 kubeconfig 里多个 context 时，会话启动时派生一份临时 kubeconfig，钉住 `current-context` 与默认 namespace | `helm`、`k9s`、脚本看到的都是同一个集群；配置目录里的原文件不被改写 | 多一个临时文件的生命周期；相对路径要处理（见 §7.1） |
| D20 | 二进制查找顺序：`~/.kubeterm/bin` 存在就用它，否则用 exe 旁的 `bin/`（winpty DLL 始终在 exe 旁） | 绿色 zip 解压即用；用户目录只放集群配置 | 两套位置，文档要说清；用户自己放 bin 后行为会切换 |
| D21 | `kubeterm.exe --smoke`：无窗口跑一次本地会话并打印终端屏幕，供 CI 和 WinRM 里的服务器验证 | 服务会话、CI runner、WinRM 都没有桌面但能跑 winpty | 只覆盖本地 shell 一条路径 |
| D22 | 每个会话的 PATH 前缀 = 该连接选中的 kubectl 目录 + `bin/tools` | 用户要能直接敲 `kubectl get pods`，而不是完整路径；也保证脚本/子进程拿到同一个版本 | PATH 随会话变化；本地 tab 用默认 kubectl |
| D23 | 一套自绘主题（`src/theme.rs`）与自绘 tab 条：motty 式药丸 tab、连接色圆点、hover 才显示关闭钮、右下角三个低调动作；对话框居中 | 默认 egui 控件成片灰色按钮，像临时拼的；用户要求好看 | chrome 需自己维护布局与命中判定 |
| D27 | UI 工作台重构：统一画布（`bar_bg = window_bg`）＋hairline 分层；40px 内嵌标题栏（brand / 命令 pill / 自绘 caption）、44px activity rail、248px 会话·连接侧栏（过滤 / 行 / 导入）、36px tab 条；`Ctrl+Shift+P` 命令面板、`Ctrl+Shift+B` 切侧栏；无边框窗口（`with_decorations(false)` + 自绘 min/max/close + 拖拽 / 边缘 resize / 双击最大化） | 用户反馈 D26「中规中矩，品味不够」，点名看 Nexterm / OxideTerm；两者的 workbench 结构 + quiet precision 设计系统都把重心放在「同一画布 + 层级分明的 rail/侧栏」 | 无边框后 caption 自己画；侧栏开关改变 `content_rect`，命中 / 滚动 / 状态条宽度都要从它派生；窗口 <720 自动隐藏侧栏 |
| D26 | UI 全面升级：46px tab 条（品牌标 + kind 图标 tab + 连接色顶条）、26px pane 状态条（ctx/ns/kubectl 键值对 + 分屏计数）、圆角分屏把手/滚动条/焦点描边、egui::Modal 对话框（外观/kubectl/终端 tab、主题缩略卡、pod 行卡、快捷键一览）、`src/icons.rs` 矢量图标与程序化窗口图标；修 BGRA 通道交换 | 第一版自绘 UI 仍有 egui 默认控件味、chrome 层次弱；用户要求全面视觉效果升级 | 模态的输入门控与 Esc/遮罩关闭要自己接线；预览工具（headless egui）只做设计稿不替代 RDP 验证 |
| D28 | UI 按 `docs/gemini_generated/ui_design_specification.md` 的 Floating-Island 规范实现：8px window pad + 6px gutters；36px 无边框标题栏（品牌 + 4 个布局按钮 + caption）；46px 活动栏岛（3×20 accent 指示条）；250px 连接侧栏岛（「连接 (N)」+ 4 个 ghost 按钮、30px 过滤框 Ctrl+F、带环境徽章的 3 行连接卡片）；活动 tab = bg_selected + 2px accent 顶条 + 竖分隔线；底部 28px workspace 状态岛（Connected/Shell/K8s + UTF-8 / Ln,Col）；固定设计色板（canvas #0D1015、island #13161D、terminal #11141A、accent #3B82F6 等） | 用户提供设计稿并明确“参照执行”；取代 D27 的 workbench 造型 | 终端 ANSI 仍取自所选 scheme；默认侧栏页改为连接页；每 pane 状态条移除；连接卡片第三行为 kubectl 版本（无实时 Pod 遥测） |
| D29 | 按 `docs/ui/kubeterm-简约版.svg/png` 的极简线框实现 **Minimal Paper**：浅暖纸 #F7F7F5 + 白纸工作区 + 墨黑 #1E1E1E + hairline #E0E2DE + 单一 accent #1971C2；40px 标题栏、36px tab 条、236px 的 Sessions/Connections 上下堆叠侧栏（无 rail、无过滤框）、28px 状态条；窗口 pad/gutter 归零，4px 卡片/6px 弹窗；选定项只描 1px 蓝边。默认终端 scheme 改 `github-light`，终端 palette 仍由 scheme 决定而 chrome 固定浅色。Sessions 超出 42% 上限显示 `+N more`。筛选/全部动作收进 `Ctrl+Shift+P` 命令面板 | 用户按 `docs/ui/` 的简约线框要求极简版；取代 D28 的浮动岛造型 | 去掉 rail、过滤框、分割线按钮和 Ctrl+F；操作仍走命令面板/快捷键。`kubeconfig_details` 一次解析补上连接卡片和状态条的 API server。旧配置若仍是深色 scheme，只影响终端 canvas。尚未 RDP 实测 |
| D25 | shell 进程退出（`exit` 或崩溃）→ 关闭它所在的 pane；是该 tab 最后一个 pane 就关 tab；窗口空了自动开一个本地 tab | 原实现 `alive` 信号没人读，exit 后 tab 挂着死 pty、键盘输入被丢弃，看起来像卡死 | 退出后 tab 直接消失、看不到最后输出；走与 Ctrl+Shift+Q 相同的关闭路径 |
| D24 | 配色参考 motty：内置它的 11 个 scheme（Windows Terminal / Dracula / Nord / One Dark / Tokyo Night / Gruvbox Dark / Monokai / Solarized Dark·Light / GitHub Light / One Light），支持 `~/.kubeterm/schemes/*.xresources`；界面 chrome 由 scheme 背景按 motty `paletteFromScheme` 混色派生（暗色：shell+4%、surface+7%、tab+7%、tabHover+12%、tabActive+19%、line+15%…；浅色反向），终端 ANSI/前景/光标也来自 scheme；设置→配色 选择，写 `config.toml` 的 `theme`，重启生效；默认 `tokyo-night` | 一套颜色管终端+界面、可换；用户明确说参考 motty 的配置 | 浅色 scheme 要切 egui light 视觉；自定义方案只解析 Xresources 里 background/foreground/cursorColor/color0..15 |

## 5. 形态

```
┌─ kubeterm ────────────────────────────────────────────────┐
│ [● 生产-A  default] [● 测试-B  kube-system] [+]           │  tab 条
├───────────────────────────────────────────────────────────┤
│ $ kubectl get pods                                        │
│ NAME                READY   STATUS    AGE                  │
│ web-7d9c8f5b6-4xk2p 1/1     Running   3d                  │
│ 生产-A · ctx=prod-a · ns=default · kubectl 1.34    ← 状态栏│
│ ─────────────── 分割线（可拖动） ────────────────────────  │
│ [12:01:03] server listening on :8080                      │
│ 生产-A · ctx=prod-a · ns=default · logs:web-…       ← 状态栏│
└───────────────────────────────────────────────────────────┘
```

- **tab** = 一个连接（kubeconfig + context + 默认 namespace）。同一连接可以开多个 tab。
- **pane** = tab 内拆分的终端；每个 pane 是独立 shell 进程，共享该 tab 的 `KUBECONFIG`。
- **窗口** = 一组 tab。拖出 tab 条 = 新窗口；拖进另一个窗口的 tab 条 = 合并；拖走最后一个 tab = 关窗。
- **本地 shell tab** = 不绑定连接的 tab，用来跑 git / scp / 看文件。

## 6. 架构

```
┌──────────────────────────── app（进程） ────────────────────────────┐
│                                                                    │
│  ui (egui)          tabs & panes         sessions        layout     │
│  ─────────          ────────────         ────────        ──────     │
│  渲染单元格         tab/pane 树          会话注册表       持久化      │
│  键位仲裁          拖拽/合并              spawn/kill       恢复       │
│      │                  │                   │                       │
│      └──────────┬───────┴─────────┬─────────┘                       │
│                 │                 │                                 │
│            term (VT)          pty (trait)                           │
│         alacritty_terminal    ├─ winpty   (Server 2016)             │
│         单元格网格 / 滚动区    └─ conpty   (2019+)                   │
│                 │                 │                                 │
│                 └────────┬────────┘                                 │
│                          │                                          │
│                    内核进程（busybox ash / kubectl / 日志跟随器）      │
└────────────────────────────────────────────────────────────────────┘
```

三条 seam，每条都只有一个实现细节藏在后面：

1. **`pty` trait**：`read`/`write`/`resize`/`wait`/`kill`。winpty 与 ConPTY 是它的两个适配器；终端与 UI 都不知道自己跑在哪个上。这是整个设计里唯一"必须在 2016 上验证"的 seam。
2. **term 的进出**：字节进，`Row`/`Cell` 网格出。渲染器只读网格，不认识转义序列；VT 只认字节，不认识 egui。
3. **session**：一个 session 拥有 pty + term + 滚动区 + 状态栏数据（连接、context、ns、kubectl 版本）。UI 只跟 session 打交道。

不放进任何模块的东西：`KUBECONFIG` 的拼装（属于 session 的创建参数）、kubectl 版本解析（属于配置层）、日志跟随的重连判断（属于日志会话）。

## 7. 关键机制

### 7.1 KUBECONFIG 注入

会话创建时，把该连接的 kubeconfig 交给子进程：`KUBECONFIG=<.kubeterm/clusters/<slug>/kubeconfig.yaml>`。

**决定 (D19)**：会话启动时派生一份临时 kubeconfig，把它钉在这个 tab 的 context 上。

- 读 `.kubeterm/clusters/<slug>/kubeconfig.yaml`，把 `current-context` 设成连接选定的 context，并把该 context 的 `namespace` 设成连接的默认 namespace。
- **派生文件写在原文件旁边**（`.kubeterm/clusters/<slug>/.session-<id>.yaml`，gitignore），不要写到 `%TEMP%`。原因：kubeconfig 里的 `certificate-authority`、`client-certificate` 常是**相对路径**，换个目录就失效；同目录派生是最省事的解法，也避免我们去做路径重写。
- `KUBECONFIG` 指向派生文件；会话结束时删除，启动时再扫一遍残留（进程被杀时会留下）。
- 原文件不动，所以 `git status` 永远干净，也不会因为客户端改写而和别人的版本冲突。

为什么不选"包一层 `kubectl --context`"：那只有 `kubectl` 生效，`helm`、`k9s`、`kubectl` 插件和用户脚本都看不到；而"会话身份"必须是整个 shell 环境的属性，不是某一条命令的参数。

### 7.2 kubectl 版本

```
.kubeterm/bin/kubectl/<version>/kubectl.exe
```

- 连接配置里存 `<version>` 或 "跟随默认"。
- 识别：运行 `kubectl version --client -o json` 取 `clientVersion.gitVersion`，与目录名校验，不一致时以二进制自报为准并提示。
- 安装：从 `dl.k8s.io/release/v<version>/bin/windows/amd64/kubectl.exe` 下载；镜像地址可配（内网）。

### 7.3 日志 pane

一个日志 pane = 一个终端 pane，里面运行一个小型跟随器（不是 `kubectl logs -f` 裸跑）：

1. 由连接 + namespace + pod 名解析出 workload 的 selector（`kubectl get pod -o json` 读 ownerReferences，再读上级的 spec.selector）。
2. 起 `kubectl logs -f --timestamps <pod> -c <container>`。
3. pod 结束（滚动更新）时，按 selector 找新的 pod，续上，并在输出里插一行 `--- 切换到 <新 pod> ---`。
4. 用户关闭 pane 时杀掉跟随器与 kubectl。

### 7.4 拖标签

egui 的 viewport 可以开多个 OS 窗口，但没有跨窗口拖放：

- 按下时记录 tab 与窗口；
- 拖动中轮询光标与各窗口矩形；
- 松手时：在别的窗口的 tab 条内 → 合并；在窗口外 → 新建窗口承载该 tab；原地 → 不动；
- 拖走某窗口最后一个 tab → 关闭该窗口。

v1 先把"拖出窗口 = 新窗口"做可靠，"精确落进另一个窗口的 tab 条"作为增强。

**实现（2026-12-15）**：两条都做了。`src/drag.rs` 的 `hit_test` 是纯函数（窗口客户区、按 DPI 缩放的标签栏高度、自下而上的窗口顺序）：拖到别的窗口标签栏 → 合并并聚焦目标窗口；拖到所有窗口外 → 在指针处新建窗口；落在窗口主体或原窗口 → 不动。`src/pointer.rs` 在 Windows 上轮询 `GetCursorPos`/`GetAsyncKeyState`，因此拖出窗口或窗口外松手不会丢；`src/window.rs` 每个窗口独立 egui/canvas/tab 列表，`src/main.rs` 负责在窗口间移动 `Session` 和关闭空窗口。窗口空转不再按 60fps 重绘：pty 轮询在 `about_to_wait`，有新输出才请求重绘。

### 7.5 配置目录

```
.kubeterm/
  config.toml              # 全局：默认 kubectl 版本、字体、主题、键位覆盖
  clusters/
    prod-a/
      connection.toml      # 名字、颜色、context、namespace、kubectl 版本
      kubeconfig.yaml      # 该集群的配置（含凭据，按 D9 进 git）
  bin/
    kubectl/<version>/kubectl.exe
    tools/                 # PATH 最前；jq/yq/rg 在这里，用户也可自己丢
  layout.toml              # 上次的 tab/pane 结构（只存结构，不存进程）
```

`bin/`、`*.tmp`、派生 kubeconfig 一律 gitignore。

### 7.6 单实例

命名管道 `\\.\pipe\kubeterm-<user>`。第二次启动把自己的意图（打开某连接 / 仅激活）发给已有实例，然后退出。

## 8. 风险与待验

| 风险 | 何时知道 | 退路 |
|---|---|---|
| ~~winpty 在 2016 上拿不到可用 TTY~~ | 已验证通过（P2） | —— 风险关闭 |
| 全屏程序（vim/less/`kubectl edit`）在 winpty 下的交互与 resize 重绘 | 实现期第一次真实 `exec -it` | 若体验不可接受，改用"外部 conhost 窗口"承载全屏程序 |
| ~~egui + wgpu 在 RDP 下刷新满屏滚动不够快~~ | 已测：RDP 下 wgpu 无适配器、glow 只有 OpenGL 1.1 | 已转 CPU 光栅 |
| ~~CPU 光栅刷屏时吃满一个核~~ | 已解：自写循环 + 终端画布，60fps 刷屏 CPU 43% | —— 风险关闭（每帧 7ms 地板仍是整窗 blit+present，可再优化） |
| 多窗口与 Chrome 式拖标签 | 实现期 | 自写窗口循环的下一步；拖拽命中判定在 RDP 下要实测 |
| 跨窗口拖标签判定不稳 | 实现期 | 只用"拖出 = 新窗口" |
| BusyBox ash 缺少团队依赖的某个工具 | 使用期 | 丢进 `tools/`；或改用 Git Bash（改配置即可） |
| 凭据随 git 扩散 | 长期 | 逐连接开关 + 本地 DPAPI 加密 |
| BusyBox 是 GPLv2 | 分发前 | 随包提供源码与许可文本；或换成 MIT 的 coreutils 组合 |

## 9. 明确延后

kubeconfig 的导入交互（粘贴 / 选文件）、日志过滤与高亮、命令面板、键位自定义 UI、主题、自动更新与代码签名、IME 行为验证、多用户共享、port-forward 面板、SSH 到跳板机。

## 10. 术语

- **seam**：可替换的接缝。本设计有三条：pty、term 的进出、session。
- **module / interface / implementation**：模块通过接口暴露能力，实现在接口后面。接口是测试面——`pty` 之所以是接口，就是为了能在 mac 上用假实现测终端。
- **locality**：一个改动应该只落在一个模块里。日志重连策略只属于日志会话，不该散进 UI。
- **leverage**：一个接口服务多个调用方。`pty` 服务终端与测试；session 服务 UI、布局与重启恢复。

## 11. 变更记录

- 2026-12-14：初版。设计与 spike 范围由一轮 grilling 定稿。
- 2026-12-15：P3 通过（CPU 光栅 + 终端画布，60fps 刷屏 CPU 43%）；产品骨架落地（pty/term/config/session/canvas/window loop），CI 打出绿色 zip；D20、D21 补充。
- 2026-12-15（续）：多窗口 + 拖标签实现（`src/window.rs`、`src/drag.rs`、`src/pointer.rs`）；拖拽命中判定 7 个单测 + 活动标签 3 个单测，共 30 个测试；Windows 目标 `cargo check` 通过。
- 2026-12-15（再续）：在 Server 2016 build 14393 RDP 上实测多窗口拖标签通过（拖出建窗、拖入标签栏合并、拖走最后一个标签关源窗口、落在窗口主体不动、幽灵标签、移动后输入/重排）；修复标签栏每帧不清屏导致旧标签和幽灵残影（`41ab090`）。不同 DPI 缩放待测。
- 2026-12-15（分屏）：分屏 pane 实现并在 Server 2016 RDP 实测通过（`ed0aee5`）：`src/layout.rs` 二叉布局树（拆分/关闭折叠/分隔线拖动/方向焦邻）+ `src/window.rs` 每 pane 独立 session/canvas；`Ctrl+Shift+D/E/Q` 与 `Ctrl+Shift+方向键`、点击聚焦、拖分隔线；带 pane 的 tab 仍可跨窗口搬迁。遗留：winpty resize 重绘会重复旧输出。
- 2026-12-15（选择/剪贴板/滚动条）：鼠标选区（反色高亮，网格行锚定，反向拖动）、`Ctrl+Shift+C/V` 复制粘贴（Win32 剪贴板，bracketed paste 支持）、每 pane 滚动条（点击/拖动，几何纯函数有单测）；修正 `Terminal::snapshot` 的回滚偏移映射（回滚后终于显示正确内容）。Server 2016 RDP 实测通过（`4c03d50`）。
- 2026-12-15（选词/选行）：双击选词（Semantic）、三击选行（Lines），500ms/4px 连击判定；Server 2016 RDP 实测并验证剪贴板内容（`ba26389`）。
- 2026-12-15（UI 重做，D26）：主题梯子/新 token、icons.rs 矢量图标与 app icon、tab 条与状态条重排、圆角分屏/滚动条/焦点描边、egui::Modal 四个对话框 + 快捷键一览、模态输入门控、BGRA 通道修复；`KUBETERM_UI_PREVIEW=1 cargo test preview::render_ui_preview_when_asked` 出无窗口设计稿；单测 66→71；Server 2016 RDP 实测通过（`b31650a`）。
- 2026-12-15（UI 工作台，D27）：统一画布主题、44px rail + 248px 会话/连接侧栏、40px 内嵌标题栏 + 自绘 caption、无边框窗口（拖拽/边 resize/双击最大化）、`Ctrl+Shift+P` 命令面板 / `Ctrl+Shift+B` 切侧栏；Server 2016 RDP 实测通过（`e94a1fd`）；单测 71→72；截图 `docs/screenshots/2026-12-15-ui-workbench-*.png`。
- 2026-12-15（批量推进，当天已实测；见 HANDOVER 验证记录）：日志 pod 选择器（后台线程列举 pod + 过滤 + 连接/namespace 选择，follow 脚本用 `$K` + `--timestamps`）；每 pane 状态栏（连接/ctx/ns/kubectl 版本）与 tab 颜色条；内嵌 Noto Sans Mono CJK SC（OFL，2:1，`config.toml font` 可替换）；布局持久化 `layout.toml`（多窗口/tab/分屏树）；命名管道单实例（`activate` / `--open <slug>`）；kubectl 版本设置与下载（`kubectl_mirror`）；xterm 按键编码（F1–F12、修饰键、Alt 前缀、Shift+Tab/Insert、Shift+PageUp/Down 回滚）；io 线程合并/节流 pty resize（40ms）。随后修复首提示符被滚动优化误删、GB2312 字体子集化（16→1.8MB）与 420→76MB 内存、热启动约 0.76s。
- 2026-12-16（Minimal Paper，D29）：按 `docs/ui/` 极简线框重构 chrome/sidebar/status（无 rail 与浮动岛；Sessions/Connections 上下堆叠；Paper token；默认 scheme `github-light`；`kubeconfig_details` 单次解析）；`cargo test` 73 项通过，headless 设计稿与 `docs/ui/README.md`；Server 2016 RDP 尚未复测。
