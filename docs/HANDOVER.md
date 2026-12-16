# kubeterm 交接状态（2026-12-15）

> 这份文档是给"没有聊过天"的人或下一次会话看的。读完它 + `design.md` + `spike/SPIKE.md` 就能接上。
> 细节在 `docs/design.md`（决策与风险）、`spike/SPIKE.md`（三项可行性验证的证据）。

## 一句话

Windows Server 2016 上的 kubectl 客户端：终端优先，单进程多窗口、标签页；每个 tab 是一个集群会话（`KUBECONFIG` 钉住 context/namespace），或本机 shell，或日志跟随；绿色 zip 解压即用。

## 当前状态

| 事项 | 状态 |
|---|---|
| 设计决策 D1–D27 | 已确认，见 `design.md` |
| UI 全面升级（D26） | ✅ 已实现 + Server 2016 RDP 实测（`b31650a`）：新 tab 条 / 状态条 / 图标 / 圆角分屏与滚动条 / 五个 modal（新建标签、导入、日志、设置、快捷键）/ 程序化窗口图标；修了终端 BGRA 通道交换。截图 `docs/screenshots/2026-12-15-ui-redesign-*.png` |
| UI 工作台重构（D27） | ✅ 已实现 + Server 2016 RDP 实测（`e94a1fd`）：无边框内嵌标题栏 + 自绘 caption、44px activity rail、248px 会话/连接侧栏、统一画布主题、命令面板 Ctrl+Shift+P、边拖窗口 resize / 双击最大化。截图 `docs/screenshots/2026-12-15-ui-workbench-*.png` / `-win-*.png` |
| UI 极简 Paper（D29） | ✅ 本机实现 + headless 设计稿（2026-12-16）：按 `docs/ui/kubeterm-简约版.svg` 做纸白极简版，去掉 rail/浮动岛，Sessions/Connections 上下堆叠，蓝边选中，默认终端 scheme 改 `github-light`；`cargo test` 73 项通过。✅ Server 2016 RDP 全量复测（`eede629` + `47bd925`，见下）。截图 `docs/screenshots/2026-12-16-minimal-2016-*.png`，说明 `docs/ui/README.md` |
| P1 VT 解析 | ✅ 通过 |
| P2 winpty 真 TTY | ✅ 在 Server 2016 build 14393 上通过（含 session 0） |
| P3 渲染性能 | ✅ 通过：CPU 光栅 + 终端画布，60fps 刷屏 CPU 43% |
| 产品骨架 | ✅ 可运行：pty / term / config / session / canvas / window loop / logs / dialogs |
| 多窗口 + Chrome 式拖标签 | ✅ 已在 Server 2016 RDP 实测通过（build 14393，session 2，1440×900，`41ab090`）：拖到别的窗口标签栏 = 合并，拖出所有窗口 = 在该处新建窗口并聚焦，拖走单标签窗口的最后一个标签 = 源窗口关闭，落在原窗口/别的窗口主体 = 不动；拖动中幽灵标签跟光标，移动后的 tab 仍能输入和按窗口尺寸重排。该版本本机 30 个测试通过、Windows 目标 `cargo check` 通过。不同 DPI（≠100%）缩放下的拖拽未测 |
| 分屏 pane | ✅ 已实现并在 Server 2016 RDP 实测（`ed0aee5`）：一个 tab 内可嵌套拆分，每个 pane 是独立 shell 会话、共享该 tab 的 `KUBECONFIG`；焦点 pane 有边框。快捷键：`Ctrl+Shift+D` 左右分屏、`Ctrl+Shift+E` 上下分屏、`Ctrl+Shift+Q` 关闭焦点 pane（最后一个 pane 则关 tab）、`Ctrl+Shift+方向键` 切换焦点 pane；鼠标点击 pane 聚焦，拖动分隔线调整比例 |
| 选中 / 复制粘贴 / 滚动条 | ✅ 已实现并在 Server 2016 RDP 实测（`4c03d50` + `ba26389`）：鼠标拖动选择（选区反色高亮，锚定网格行，反向拖动同样支持）；双击选词（`SelectionType::Semantic`）、三击选行（`SelectionType::Lines`，含换行续行）——点击间隔 ≤500ms 且位置差 ≤4px 视为连击；`Ctrl+Shift+C` 复制选区到 Windows 剪贴板，`Ctrl+Shift+V` 粘贴（终端开启 bracketed paste 时自动包 `ESC[200~…ESC[201~`，否则换行转 `\r`）；每个 pane 右侧有滚动条（只在有回滚历史时出现），可点击/拖动，鼠标滚轮照常滚动焦点 pane |
| 日志面板 pod 选择器 | ✅ 已实现（`e7eb095`，已实测）：对话框可选择连接、namespace、点「加载 pods」在后台线程跑 `kubectl get pods -o json`，pod 列表带 phase、容器列表、可过滤、可打开；多容器 pod 可选 container；日志跟随脚本改用连接选定的 `$K` 并加 `--timestamps`（已修掉原来写了 `$K` 却调用 PATH 里 `kubectl` 的问题）。demo 集群是假地址，只能测错误态；JSON 解析有单测 |
| 会话状态栏 + tab 颜色条 + kubectl 版本 | ✅ 已实现（`e7eb095`，已实测；后续 `74eb5de` 移到底部）：每个 pane 底部 18px 状态栏显示 `连接 · ctx=… · ns=… · kubectl x.y.z`；状态栏点击只聚焦不选区；tab 标题 = 连接名 · namespace；`connection.toml` 的 `color` 支持 `#rgb/#rrggbb` 和基本颜色名；kubectl 版本用 `kubectl version --client -o json` 检测并缓存；有效 context/namespace 会从 kubeconfig 解析 |
| 内嵌 CJK 等宽字体 | ✅ 已实现（`e7eb095`，已实测）：`assets/NotoSansMonoCJKsc-Regular.otf`（SIL OFL 1.1，GB2312 子集约 1.8MB / 7,875 glyph；完整字库可从旧 commit 找回或用 `font=` 指定）作为终端主字体，Latin/CJK 宽度严格 2:1（单测校验）；`config.toml` 的 `font = "路径"` 可替换；egui 中文回退也用它；字体只解析一次、pane 共享 `Arc<Font>` |
| 布局持久化（D13） | ✅ 已实现（`e7eb095`，已实测）：`.kubeterm/layout.toml` 保存多窗口 / 多 tab / 连接 slug / 分屏树与比例 / active tab / 焦点 pane / 窗口内尺寸与窗口位置（x/y）；启动时重建新 shell 会话并恢复分屏；布局变更后在 `about_to_wait` 落盘（临时文件 + rename），关闭最后一个窗口时保存当前快照 |
| 单实例（D7） | ✅ 已实现（`e7eb095`，已实测）：每用户命名管道 `\\.\pipe\kubeterm-<user>`；首次启动创建监听线程并通过 EventLoopProxy 投递消息，再次启动写 `activate` 或 `--open <slug>` 后退出；已有实例聚焦最后一个窗口或打开对应连接 |
| kubectl 版本管理（D10） | ✅ 已实现（`e7eb095`，已实测）：设置对话框列出已安装版本、设为默认、在后台线程按 `kubectl_mirror` 下载指定版本（PowerShell + TLS 1.2 到 `bin/kubectl/<version>/kubectl.exe`），并可在 UI 编辑 `config.toml` 的 `font` 与 `kubectl_mirror`；导入 kubeconfig 对话框可选 kubectl 版本与标签颜色（写入 connection.toml） |
| 终端按键编码 | ✅ 已实现并补单测：F1–F12、Insert/Delete、Shift+Tab、带 Shift/Ctrl/Alt 修饰的方向键/Home/End/PageUp/PageDown、Alt+字符前缀、Ctrl+Space/Ctrl+Backspace；Shift+PageUp/PageDown 走回滚；滚轮按指针所在 pane 滚动 |
| 单元测试 | 72 个（config（含 layout 序列化、kubectl URL、有效 context/namespace）、logs（含 pod JSON）、term（含选择/回滚/选词选行）、canvas（含 2:1 CJK 字体）、theme、icons（app icon）、BGRA/圆角像素、拖拽命中、分屏布局/滚动条几何、按键编码、palette 过滤、保存分屏树），`cargo test` 不需要 Windows；可选 headless 预览见上 |
| CI | `probe` / `checks` / `product` 三个 job，全绿；`product-bin` 分支发布 `kubeterm.exe` 和 `kubeterm.zip` |

## 在 Server 2016 上验证过的（2026-12-15）

- `kubeterm.exe --smoke`（WinRM session 0）：winpty + busybox + 终端模型，`uname -a` 输出正确。
- GUI（RDP session 2）：窗口居中、tab 栏、终端画布、键盘输入（含空格）、中文字体、`+`/`导入`/`日志` 对话框。
- 集群 tab：`demo · kube-system — kubeterm`；`echo $KUBECONFIG` 指向 `.session-<pid>.yaml`，`cat` 出来 `current-context`、`namespace` 已改，相对证书路径保留。
- 连按回车提示符异常（构建 `6840dfb`，RDP 自动化）：
  - 现象：空白 local / demo 连按 5 次回车 → 提示符消失，只剩 3 个白色方块。
  - 根因：`Canvas::scrolled_by_one` 比较方向写反（用 `screen[i]==previous[i-1]`，而 `scroll_up_one_row` 的 `copy_within(shift..,0)` 是内容上移）。空白 shell 连按回车时 prompt 逐行重复、正好满足这个“下移”比较 → 被当成滚动优化，把 prompt 滚出并只画了空白的最后一行。
  - 修复：改为真加滚动方向 `screen[i]==previous[i+1]`（最后一行永远重画）。新增回归测试 `repeated_prompt_rows_are_not_mistaken_for_a_scroll`、`a_real_scroll_up_still_matches_a_full_redraw`（临时改回旧方向时前者失败）。
  - 实测：local、demo 各连按 5 次回车 → 6 行完整 `~ #`，光标在最后一行。截图：`docs/screenshots/2026-12-15-enter-bug.png`（修复前）、`-enter-fixed-local.png`、`-enter-fixed-demo.png`。
- 状态栏移到底部（构建 `74eb5de`，RDP 自动化）：
  - 每个 pane 的 `连接 · ctx=… · ns=… · kubectl x.y.z` 状态条从 pane 顶部挪到底部（终端从 pane 顶部起、底部留 status_px；点击状态条仍只聚焦不选区）；分屏后每个 pane 各自底部一条（截图 `2026-12-15-status-bottom-demo.png`、`-split.png`）。
  - 顺带发现：窗口按整屏 1440×900 居中时底边在 y≈882，被 40px 任务栏（工作区到 860）盖住，底部状态条正好看不见。新增 `SPI_GETWORKAREA`，新建/恢复的窗口先夹进工作区（只在主显示器上生效），窗口会上移到可见范围。
- 修 `exit` 卡住（构建 `3763016`，RDP 自动化）：
  - 现象：tab 里 `exit` 回车后“卡住”——旧提示符还在但输入没反应。
  - 根因：io 线程在 shell 退出时发 `alive` 信号，UI 从未读 `Session::alive()`；tab 继续显示死掉的 pty，键写进已断开的 control 通道。
  - 修复：`alive()` 锁存退出（原 `try_recv().is_err()` 会在消息被消费后把死 shell 当活着）；`WindowState::pump` 每帧检查每个 pane，死了就 `remove_pane`（同 Ctrl+Shift+Q），最后一个 pane → 关 tab；窗口空了 → 开一个本地 tab。
  - 实测：单 tab `exit` → demo tab 关、自动开本地 tab；`Ctrl+Shift+D` 分屏后在 pane 里 `exit` → 只关那个 pane、剩下的铺满；2 个 tab 时 `exit` 一个 → 剩下 1 个 tab。截图：`docs/screenshots/2026-12-15-exit-last-tab.png`、`-exit-split-before/after.png`、`-exit-two-tabs/after.png`。
- 配色系统参考 motty（构建 `55376ce`，RDP 自动化）：
  - `src/schemes.rs`：移植 motty 的 11 个内置 scheme（同一份颜色/名字），`~/.kubeterm/schemes/*.xresources` 可加自定义；`src/theme.rs::Theme::from_scheme` 按 motty `paletteFromScheme` 的混色规则从背景派生 chrome（shell/surface/tab/tabHover/tabActive/line），`canvas.rs` 的 BG/FG/ANSI 来自 scheme 的 `TermPalette`。
  - 设置 → 配色 下拉 11 项（截图 `2026-12-15-theme-picker.png`/`-theme-picker-list.png`），选 Nord → 保存 → `config.toml` 写入 `theme = "nord"` → 重启后 Nord 生效（`-theme-nord.png`）。另外直接改 config.toml 验证了 Dracula（`-theme-dracula.png`）、GitHub Light 浅色（`-theme-github-light.png`，egui 切 light 视觉）；默认 Tokyo Night（`-theme-tokyo-night.png`）。
  - 配色改动在**重启后**生效（设置里写明了）；tab 条改为 motty 式药丸（tab/tabHover/tabActive）。
- 主题重做 + kubectl 直接可用（构建 `851c022`，RDP 自动化）：
  - `kubectl version --client` 在集群 tab 里直接可用（之前报 not found：PATH 只有 `bin/tools`，从未包含 `bin/kubectl/<version>`）。现在 `session_env` 把该连接选中的 kubectl 目录放在 PATH 最前（D22），返回 `Client Version: v1.31.6` / `Kustomize Version: v5.4.2`（该 tab 的 kubectl；不是 PATH 里的其他版本）。
  - UI 重做（D23）：`src/theme.rs` 深色调色板 + egui 样式；自绘 tab 条（圆角、连接色圆点、活动 tab 融入终端背景、accent line、hover 才出现关闭钮、`+` 胶囊、右侧低调的 导入/日志/设置）；终端 ANSI 调色板刷新；对话框居中、设置对话框重排文案；pane 状态栏/分隔线/滚动条/焦点边框统一主题色；GUI 启动不再带黑色控制台窗口（`ShowWindow(GetConsoleWindow(), SW_HIDE)`，`--smoke` 保留控制台）。
  - 截图：`docs/screenshots/2026-12-15-ui-theme.png`、`2026-12-15-ui-kubectl-name.png`、`2026-12-15-ui-settings.png`。
- 多窗口拖标签（新构建 `41ab090`，RDP 里用 Win32 `SetCursorPos`/`mouse_event` 模拟鼠标 + 计划任务跑 PowerShell 截图）：
  - 从 `demo + local` 窗口把 `local` 拖出到桌面 → 指针处新建 `local` 窗口，原窗口保留 `demo`。
  - 把单标签窗口的 `local` 拖到另一窗口标签栏 → 合并成 `demo + local`，源窗口关闭、目标窗口聚焦。
  - 把单标签窗口的 `local` 拖到所有窗口外 → 新建窗口，源窗口关闭。
  - 拖到本窗口/另一窗口的终端主体 → 不做任何变化；拖动中目标窗口显示幽灵标签（`local`）。
  - 移动后的 `local` 标签里 `echo MOVED-OK; uname -a` 正常输出，缩窄窗口后换行正确。
  - 截图：`docs/screenshots/2026-12-15-drag-ghost.png`、`2026-12-15-drag-merged.png`、`2026-12-15-two-windows-typing.png`。
- 分屏 pane（构建 `ed0aee5`，同样用 RDP 里 Win32 鼠标/键盘自动化）：
  - 当前 tab 按 `Ctrl+Shift+D` → 左右两 pane；左右各输入 `echo LEFT-PANE` / `echo RIGHT-PANE` 输出到各自 pane，点击左 pane 后焦点边框移动、输入进入左 pane。
  - 在左 pane 按 `Ctrl+Shift+E` → 左列上下再拆一个 pane（三层嵌套），新 pane 自动聚焦并可输入 `echo BOTTOM-LEFT`。
  - 拖动竖直分隔线把左列拖宽 → 左右 pane 重新布局；`Ctrl+Shift+方向键` 把焦点移到右侧 pane 并输入 `echo NAV-RIGHT` 正常。
  - `Ctrl+Shift+Q` 关闭焦点 pane，父 split 折叠，剩余 pane 保留焦点边框。
  - 带两个 pane 的 tab 拖到窗口外 → 两个 pane 一起搬到新窗口并重绘，源窗口关闭。
  - 截图：`docs/screenshots/2026-12-15-split-horizontal.png`、`2026-12-15-split-nested.png`。
  - 发现：拖动分隔线/缩放窗口触发 winpty `set_size` 重排时，终端里已有输出可能出现重复行/错位（窗口 resize 与分屏共用同一路径，属于未解决的 winpty resize 重绘风险）。
- 选中/复制粘贴/滚动条（构建 `4c03d50`，RDP 自动化）：
  - `echo SELECTME-123` 后用鼠标拖动选中输出行 → 选区反色高亮；`Ctrl+Shift+C` 后同一 RDP 会话的 `[Windows.Forms.Clipboard]::GetText()` 得到精确的 `SELECTME-123`。
  - 在提示符输入 `echo ` 后 `Ctrl+Shift+V` → 粘贴出 `echo SELECTME-123`，回车执行输出 `SELECTME-123`。
  - `seq 1 120` 后右侧出现滚动条，thumb 位于底部；拖动 thumb 到顶部显示第 1 行起的历史内容，thumb 到顶；再用鼠标滚轮向下滚回到中后部内容。
  - 截图：`docs/screenshots/2026-12-15-selection.png`、`2026-12-15-paste.png`、`2026-12-15-scrollbar-tail.png`、`2026-12-15-scrollbar-top.png`。
- 双击选词 / 三击选行（构建 `ba26389`，RDP 自动化）：
  - `echo alpha beta gamma` 后在 `beta` 上双击 → 只高亮 `beta`；`Ctrl+Shift+C` 从剪贴板读到 `[beta]`。
  - 在同一行三击 → 整行（含其余列）高亮；复制得到 `alpha beta gamma\n`（Lines 选区带行尾换行）。
  - 截图：`docs/screenshots/2026-12-15-word-selection.png`、`2026-12-15-line-selection.png`。
- 截图其余在 `docs/screenshots/`。
- **本轮新增功能集中验证（2026-12-15 13:05–14:40，最终构建 `1923c8d` / `8589c23`）**：
  - 状态栏 / 颜色条 / 内嵌 CJK：窗口标题、tab 标题都是 `演示集群 · kube-system`，tab 左侧有橙色条；状态栏显示 `演示集群 · ctx=demo-ctx · ns=kube-system · kubectl 1.37.4`；中文 tab 文字正常。截图：`docs/screenshots/2026-12-15-tab-color-cjk-status.png`。
  - 布局恢复：加本地 tab、左右分屏、左列上下嵌套分屏并输入 `echo RESTORE-ME`，`layout.toml` 写入 2 个 tab、split 树、ratio、active=1、focused=2、width/height=1280×800；杀进程重启后 tab/分屏/焦点/尺寸完整恢复（终端内容按预期不保存，为新 session）。截图：`2026-12-15-layout-restored.png`。
  - 单实例：运行中再启动 `kubeterm.exe --open demo`，第二个进程 `exit=0` 且消失，进程数仍为 1，原窗口新增并激活 `演示集群 · kube-system` tab。
  - 日志 pod 选择器：用 C# 编译的 fake kubectl 连接（`clusters/fakelogs`, kubectl=`fake`）打开日志对话框 → 列出 `db-a (Pending)`、`web-a (Running)`、`web-b (Running)`；选 `web-a` 出现 `(默认/第一个) / app / sidecar` 三个容器选项；选 sidecar 打开日志 tab，标题 `logs:web-a · default`，状态栏 `ctx=ctx · ns=default · kubectl 1.37.4`，持续收到 fake 日志输出并有滚动条；重启后该日志 tab 也从 layout 恢复。截图：`2026-12-15-log-pod-picker.png`、`2026-12-15-log-container-picker.png`、`2026-12-15-log-follower-restored.png`。
  - 设置对话框：列出版本（fake 与 v1.37.4）、设为默认后 `config.toml` 写入 `default_kubectl = "v1.37.4"` 并有成功提示；`font`/`kubectl_mirror` 输入框和「保存配置」正常；新增「关闭」按钮可关闭。截图：`2026-12-15-settings-dialog.png`。
  - 中文终端：启动时经 busybox `ENV` 配置运行 `chcp.com 65001`，`chcp.com` 显示 65001，`cat C:/kubeterm/cjk.txt` 显示 `中文测试ABC`，字形正确（此前 CP936 下 UTF-8 输入/输出会变成「洵欽嫩」类乱码）。截图：`2026-12-15-cjk-terminal-utf8.png`。
  - resize 合并：`seq 1 40` 后连续 40 次 `SetWindowPos` 逐渐缩窄窗口（20ms 一次），最终只显示一份 1..40（顶部滚出 1..6），没有重复行。截图：`2026-12-15-resize-after.png`。
  - 本轮现场修复的 bug：① winpty spawn 的参数未按 Windows 命令行规则加引号，`sh -c <脚本>` 的脚本被拆成多个 argv，日志 pane 打开后 shell 直接退出（空白）；加 `quote_arg()` 后恢复正常。② 设置对话框没有关闭按钮。③ egui 文本框获得焦点时按键仍同时发给终端（输入 kubectl 版本会漏到 shell）；在 `WindowState::key` 开头判断 `egui_ctx.egui_wants_keyboard_input()` 后修复，输入 `ZZZ` 只出现在字段里，关闭后终端 `echo GATE_OK` 正常。
  - kubectl 下载（已解决）：最初 `Invoke-WebRequest -OutFile` 下 `kubectl.exe.tmp` 长时间 0 字节，根因是 PowerShell 进度 UI（`$ProgressPreference`）；在下载脚本里加 `$ProgressPreference='SilentlyContinue'` 后，手工从本地 HTTP 镜像拉 57,889,280 字节 472ms 完成。随后用用户提供的 `C:\Users\Administrator\Downloads\kubectl-1.31.6.exe` 搭 `http://127.0.0.1:18080` 本地 mirror，在设置里保存 mirror URL + 下载 `1.31.6`，成功生成 `bin/kubectl/1.31.6/kubectl.exe`（SHA256 = 24DFD3…397DDC，与原文件一致），列表出现 `1.31.6 设为默认`；设为默认写 `default_kubectl = "1.31.6"`，重启后状态栏显示 `kubectl 1.31.6`。测试后已恢复默认 `v1.37.4` 并移除 mirror。截图：`docs/screenshots/2026-12-15-kubectl-1.31.6-installed.png`、`2026-12-15-kubectl-1.31.6-default.png`、`2026-12-15-kubectl-1.31.6-status.png`。
- **第一次提示符 + 启动性能（2026-12-15 14:58–15:35，最终构建 `83c5771` / `fd4c8ff`）**：
  - 首条提示符不显示的根因：`Canvas::draw_screen` 的“向上滚一行”优化 `scrolled_by_one` 在 previous screen 全空白时所有空行也恒成立。新 tab 第一帧是空白，prompt 数据到达后重绘被误判为滚动一行，prompt 被滚出 canvas。修复：只有 previous 第一行含非空白字符才启用该优化（`c7a42cf`）；新增 `blank_previous_screen_does_not_scroll_the_first_prompt_away` 回归测试（现在 55 个测试）。实测连续 `Ctrl+Shift+T` 建 3 个新 tab、切回旧 tab、`Ctrl+Shift+D` 新分屏 pane 都立即显示 `~ #`，不需要先输入。截图：`docs/screenshots/2026-12-15-prompt-fix-new-tab.png`、`2026-12-15-prompt-fix-split.png`。
  - 启动 trace（临时插桩已删）：替换 exe 后第一次启动 `launch→main` 4.6s（随后同一 exe 二次启动仅 0.1s，疑为 Windows 对新复制的 38MB exe 的一次性扫描/加载），旧字库 `main→font parsed` 1.26s；换成子集后 0.164s，热启动 `launch→prompt` 0.76s。换 exe 后首次启动的 main 前导也从 4.6s 降到 2.5s。
  - 窗口位置持久化：`SavedWindow` 增加 `x/y`，窗口 `Moved`/`Resized` 标记 layout_dirty 并落盘；用 `SetWindowPos` 把窗口移到 (200,120)，`layout.toml` 马上写入 `x=200,y=120`，杀进程重启后窗口仍在 (200,120)（截图 `2026-12-15-window-position-restored.png`）。把 x 改成 9999 再启动会回退到居中（不会把窗口放到屏外）。提交 `0326159`，构建 `198464f`。
  - 空闲重绘：egui 的 repaint_delay 之前被 `min(200ms)` 截断，空闲时窗口每秒重绘 5 次（20s 静置 CPU 时间 0.281s）；改为上限 1s 后同场景 0.078s（约 -72%），16ms pty pump 保持不变。提交 `7a2d20e`，构建 `7f2a0e0`。
  - 字体子集化：`assets/NotoSansMonoCJKsc-Regular.otf` 从 16MB / 65,535 glyph 缩为 1.8MB / 7,875 glyph（GB2312 + ASCII/Latin-1 + 常用标点/箭头/框线/全角）。exe 38MB→10MB；WorkingSet 420MB→76MB。GB2312 之外的生僻字缺字，可用 `config.toml` 的 `font=` 指向完整 Noto 或其它字体；`cat cjk.txt` 的 `中文测试ABC` 显示正常。

- **UI 全面升级（2026-12-15 晚）**：
  - 主题梯子：`window_bg < bar_bg < surface < surface_hover < surface_active`，新增 `bar_top / field_bg / border_strong / faint / accent_hover / accent_soft / scrollbar_thumb_hover`；活动 tab 直接用终端背景（与网格连成一体）+ 连接色顶部细条；accent 取当前 scheme 的 ANSI 蓝。
  - 新增 `src/icons.rs`：手绘矢量图标（terminal / cluster / logs / plus / upload / settings / close / check / alert / keyboard …）、`paint_logo` 品牌标、`app_icon_rgba` 用 accent 瓷砖 + 提示符生成 64×64 窗口图标（`set_window_icon`，任务栏不再用默认图标，也不需要图片资源）。
  - Tab 条 46px：左边品牌瓷砖（`>_`）+ wordmark + 竖线；tab 用 kind 图标、名称 + 弱化 namespace、连接色顶部高亮、hover 淡入、活动/hover 才显示关闭 `×`、`+`；右边 [导入 日志 设置 帮助] 带图标 ghost 按钮（窄窗自动收成纯图标）；新「帮助」按钮打开快捷键一览。
  - Pane 状态条 26px：连接色圆点 + 名称 + `ctx` / `ns` / `kubectl` 键值对（key faint、value muted），本地 shell 显示 `shell 本机 BusyBox`；分屏时聚焦 pane 左侧 accent 竖条、右侧 `1 / 2`。
  - 分屏 gutter 3→5px + 中间圆角把手（hover/拖动变 accent）；滚动条 6→7px 圆头 + hover 加亮；聚焦边框改为抗锯齿圆角描边（SDF 光栅，2px accent）。
  - 对话框全部重做：`egui::Modal` 深色遮罩 + 圆角 14 卡片 + 软阴影 + 图标 tile 标题区（标题/副标题/右上关闭）+ hairline + footer；自定义 Primary / Secondary / Ghost 按钮、pill chip、notice、badge、theme card。新建标签=卡片式「本地终端」+ 集群连接摘要（无连接时内嵌「导入 kubeconfig」按钮）；导入=两列 6 字段 grid；日志=连接 pill + namespace + 过滤 + pod 行（phase 圆点、phase badge、容器数）+ 容器 chips；设置=三个 tab `外观 / kubectl / 终端与网络`（外观是 11 个 scheme 的 2 列缩略卡）；另有快捷键一览（12 条 + 键帽样式）。
  - 模态语义：modal 开着时键/滚轮/点击不再漏给后面的终端或 tab 条；Esc 或点遮罩关闭（`ModalResponse::should_close`）；文本框照常由 egui 接管。
  - 修掉一个调色板 bug：softbuffer 是 BGRA 顺序（egui 软件后端用 `ColorFieldOrder::Bgra` 做 swizzle），但终端 canvas 的 RGB 像素之前直接 blit → R/B 交换：Tokyo Night 的底在截图里是 (38,27,26) 的棕色，不是 (26,27,38) 的深蓝。现在 `blit_pane` 逐像素 swizzle，所有 raw fill 走 `bgra()`。
  - 预览工具：`KUBETERM_UI_PREVIEW=1 cargo test preview::render_ui_preview_when_asked` → `target/ui-preview/*.ppm`（headless egui 软光栅，3 遍 pass 等 area 淡入/尺寸稳定；不设环境变量时该测试立即返回）。设计稿截图 `docs/screenshots/2026-12-15-ui-redesign-*.png`（headless 渲染，不是 RDP 截图）。
  - 单测 66→71（BGRA 通道序、圆角填充/焦点描边边界、app icon）；`cargo check --target x86_64-pc-windows-msvc` 通过。
  - **Server 2016 RDP 实测**（CI 构建 `b31650a` → product-bin `8d2e2a5`，会话 2，1440×900，100%）：新 UI 启动成功；标题栏/任务栏换成了新的 `>_` 图标；点「设置」→ 外观 11 个 scheme 缩略卡（当前 Windows Terminal）→ 切 kubectl（1.31.6 默认 / v1.37.4 设为默认）→ 切 终端与网络（旧配置的 font 路径、mirror）；Esc 关；点「帮助」→ 快捷键一览，Esc 关；点「+」→ 新建标签（含 demo 卡片），**点遮罩关闭**；点「日志」→ 连接 pill + namespace + 加载后显示红色错误 notice（demo 是假地址）、「打开日志」自动禁用，Esc；点「导入」→ 两列 6 字段网格，Esc；`Ctrl+Shift+D` 左右分屏 → 聚焦 pane 蓝色圆角描边 + `1/2` `2/2` + 圆角把手；`Ctrl+Shift+Q` 关 pane 后敲 `echo UI2OK` 输出正常（模态的键鼠门控没有破坏终端）。截图：`docs/screenshots/2026-12-15-ui-redesign-win-main.png`、`-win-settings-appearance.png`、`-win-settings-kubectl.png`、`-win-settings-terminal.png`、`-win-shortcuts.png`、`-win-new-tab.png`、`-win-logs.png`、`-win-import.png`、`-win-split.png`、`-win-typing.png`。

- **UI 工作台重构（2026-12-15 晚，D27，构建 `e94a1fd`）**：参考 Nexterm 的 workbench 布局与 OxideTerm 的 "quiet precision" 设计系统（统一画布 / hairline / 双 rail / session tree / command palette）之后重做：
  - **统一画布**：`bar_bg = window_bg`、`status_bg = window_bg` — 顶栏、侧栏、终端同一底色；层次只用 1px hairline、sunken field 和 hover 高亮（去掉了上一版的顶部渐变与 glow）。
  - **布局**：40px 内嵌标题栏（左品牌 + `0.1.0`；中间「搜索会话、连接或运行命令… Ctrl+Shift+P」pill；右 sidebar toggle + 三个自绘 caption）／44px 左侧 activity rail（会话、连接、日志；底部 设置、帮助）／248px 侧栏（可关；窗口 <720 时自动隐藏）／36px 平铺 tab 条（活动 tab = 终端底 + 2px 连接色顶线）／终端／26px 状态条。`content_rect()` 变成 sidebar-aware；上区总高 `BAR_HEIGHT = CHROME_HEIGHT + TAB_ROW_HEIGHT = 76`（drag hit-test 的 tab_bar_px 也改成 76）。
  - **侧栏两页**（rail 切换）：**会话** = 过滤框 + 会话行（kind 图标、name + namespace / `本机 shell`、active accent 底 + 2px 竖条、hover 出现 ×）+ 头部 `+`/底部「新建标签」；**连接** = 过滤框 + 连接行（`ctx … · ns …`）+ 头部/底部「导入 kubeconfig」。点连接行开新 tab。侧栏过滤框是 egui TextEdit（`scope_builder` 固定 rect）；侧栏开关会 `update_layout` 重排终端。
  - **窗口无边框**：`with_decorations(false)` + Windows `with_undecorated_shadow(true)`；自绘 caption（最小化 / 最大化↔还原 / 关闭；46px 宽、hover 用 surface、关闭 hover 用 theme.danger 白 X）；空 chrome/brand 区域 `drag_started → window.drag_window()`、双击 maximize，四边 5px 内 `drag_resize_window(direction)` + resize 光标（`resize_direction_from_edges`）；`WindowAction::StartWindowDrag / Close` 回 main；`Ctrl+Shift+B` 切侧栏。
  - **命令面板**：`Ctrl+Shift+P` 或点 pill → 640px 顶部锚定 Modal；search TextEdit 自动 focus；空查询只列「命令」8 条（新建本地标签 / 左右分屏 / 上下分屏 / 导入 kubeconfig / 日志面板 / 设置 / 快捷键与手势 / 显示隐藏侧栏）；输入后搜 title / subtitle / group（含 tab 与连接）；↑↓ 选择、Enter 执行、Esc/遮罩关闭。`Icon` 增加了 Search / SplitRight / SplitDown / Sidebar；调色板/提示文案与 help 表同步加了 Ctrl+Shift+P / Ctrl+Shift+B。
  - **实测**（Server 2016 RDP，会话 2，1440×900，100%）：frameless 启动成功（无白标题栏）；侧栏 `+` → 新建标签 → 本地终端 tab（会话 2、状态条 `local · shell 本机 BusyBox`）；rail 切连接页 → 点连接 → 新 tab；sidebar toggle 收起后终端铺满（`content_rect` 重排）；`Ctrl+Shift+B` 切回；pill 点击 / `Ctrl+Shift+P` 打开命令面板（需窗口有焦点）；剪贴板粘「设置」→ 过滤 → Enter 打开设置 modal → Esc；双击 chrome 最大化（1440×860 work area）→ caption 还原；拖 chrome 移动窗口；拖右边缘改宽（1280→1380）— 边缘 resize 生效。测试里一度看到的右侧白竖条经 WindowFromPoint 查明是 test 机上的 Explorer 窗口（title=`kubeterm`）从窗口右侧露出，与本程序无关（`WS_CAPTION` 实验也复现过：去掉 caption 后窗口被移动遮住它，条就"消失"）。
  - 新增 palette 过滤单测（72 个测试）；`cargo check --target x86_64-pc-windows-msvc` 通过；截图 `docs/screenshots/2026-12-15-ui-workbench-*.png`（headless）与 `docs/screenshots/2026-12-15-ui-workbench-win-*.png`（RDP 实测）。中间被否的 v2 设计稿是 commit `d72edca`，未部署。

- **Floating-Island UI（2026-12-16，D28，`b7546f8`）**：按 `docs/gemini_generated/` 的设计规范实现，并在 Server 2016 RDP 实测：
  - 设计 token 落地为固定 chrome 色板（canvas #0D1015 / island #13161D / terminal #11141A / input #181C24 / hover #1A1F28 / selected #1E232D / border #242934、#2C3342 / text #E6EDF3、#8B949E、#636C78 / accent #3B82F6）；终端 ANSI 仍用配置的 scheme。
  - 几何：窗口 pad 8 + gutter 6；36px 标题栏（品牌 + 4 个布局按钮：侧栏/左右分屏/上下分屏/命令面板 + caption，中间命令 pill 去掉）；46px 活动栏岛（3×20 accent 指示条）；250px 连接侧栏岛（「连接 (N)」、+ 刷新 排序 … 四个 ghost 按钮、30px 过滤框「过滤连接... (Ctrl+F)」，Ctrl+F 聚焦过滤框；3 行连接卡片：chevron + K8s 图标 + 名称 + Prod/Staging/Testing 徽章，ctx·ns 行，kubectl 行）；tab 行在终端岛上（active=bg_selected+2px accent 顶条，非活动间竖分隔线，右侧 + / split / …）；底部 28px workspace 状态岛（● Connected: ctx · Shell: busybox sh · K8s: x · ns: … · 右 UTF-8 · Ln,Col · pane i/n）。
  - `connection.toml` 新增可选 `env = "prod|staging|testing"`（没有时按名字里的 生产/prod、预发/stag、测试/test 推断）。每 pane 状态条移除，由 workspace 状态岛替代（焦点 pane 的信息）。
  - 实测：主界面、Ctrl+Shift+D 分屏（焦点圆角框 + pane 2/2）、`echo ISLAND-OK; uname -a` 输入输出、env=prod 后卡片出现 Prod 徽章。截图 `docs/screenshots/2026-12-16-island-main.png` / `-split.png` / `-badge.png` / `-preview.png`。
  - 备注：此提交先在 `gpui-workbench` 分支产生（a0d1b4f），由于 CI 只在 main 触发，cherry-pick 回 main 为 `b7546f8`；`gpui-workbench` 上的 GPUI 预览未并入 main。

- **Minimal Paper UI（2026-12-16，D29，本轮）**：按 `docs/ui/` 的简约版线框（`kubeterm-简约版.svg/png` + Excalidraw 源）重做，当前 worktree 从 `502091b` 出发（不含 `feat/ui-floating-island-v2` 的后续 v2 提交）：
  - **纸面视觉**：浅暖纸 `#F7F7F5` 标题栏/侧栏、白色终端与卡片、墨黑 `#1E1E1E` 文字、hairline `#E0E2DE`、单一 accent `#1971C2`；圆角 4px（弹窗 6px）；去掉 activity rail、浮动岛、搜索过滤框、glow/渐变。`src/theme.rs::Theme::from_scheme` 固定返回这套 light Paper chrome；终端 canvas/foreground/cursor/ANSI 仍由所选 scheme 控制。默认 scheme 改为 `github-light`（`src/schemes.rs::DEFAULT_ID`），所以新装即白色终端；设置里仍可切换终端色板，但不会再改变外壳颜色。
  - **布局**：40px 标题栏（`>_ Kubeterm` 字标 + caption；无布局按钮）、36px tab 条（右侧只留 `+` 和 `…`）、236px 侧栏（Sessions 在上 / Connections 在下 / 底部 SETTINGS + 键盘图标）、28px 状态条（K8S 版本 · context · API server / Ln,Col · UTF-8）。窗口 pad/gutter 改为 0；`WINDOW_PAD=0`, `SIDEBAR_WIDTH=236`, `CHROME_HEIGHT=40`, `TAB_ROW_HEIGHT=36`。选中 tab / session / connection 使用 1px accent 描边 + 很浅的蓝色底。
  - **侧栏**：Sessions 高度按 tab 数自适应，封顶内容区 42%，超出显示 `+N more`（打开 palette）；Connections 卡片显示 `Cluster: <server>`（新增 `config::kubeconfig_details/kubeconfig_server` 解析 kubeconfig，一次 parse 同时给 ctx/ns/server；无 server 时退 `ctx · ns`）。PROD/STAGING/TESTING 变成很小、很淡的角标。不改 `connection.toml`。筛选框与 Ctrl+F 移除，全部搜索/动作集中到 `Ctrl+Shift+P`；`Ctrl+Shift+B` 仍切侧栏。
  - **弹窗**：沿用现有新建标签/导入/日志/设置/快捷键/命令面板结构，统一收到 Paper 样式（6px 圆角、较小图标块、48 alpha 遮罩、较少的圆角），主题配色卡仍显示各 scheme 的终端底色并注明“配色只作用于终端画布；界面保持 Paper 浅色主题”。
  - **预览**：`KUBETERM_UI_PREVIEW=1 cargo test preview::render_ui_preview_when_asked -- --nocapture` 已改成新布局；新生成 `01-main`, `02-split`, `03-new-tab`, `04-import`, `05-logs`, `06-08-settings-*`, `09-help`, `10-main-tokyo-night`, `11-app-icon`, `12-palette`, `13-palette-search`。`docs/screenshots/2026-12-16-minimal-*.png` 由 headless 渲染转换（非 RDP 截图）。
  - **验证**：本机 `cargo test` 73 项通过（含新增 `kubeconfig_server` 单测、theme token 测试更新、palette filter）；本机 `cargo fmt` 完成。**未做** Server 2016 RDP 实机验证；Windows 真实窗口/拖拽/DPI 待复核。说明见 `docs/ui/README.md`。


- **极简 Paper UI — Server 2016 全量回归（2026-12-16，`eede629` → `47bd925`）**：按用户要求，极简版会话交付后在 2016 RDP 上做全功能测试并修复发现的 bug。
  - **UI / 窗口**：主界面、最大/还原（双击标题栏）、拖标题栏移动、四边 resize（修复后左/右/下均验证）、标题栏 caption；Ctrl+Shift+B 收起/展开侧栏；tab 切换、`+` 新建标签对话框（本地终端）、Ctrl+Shift+W 关 tab、Ctrl+Shift+D 左右分屏、Ctrl+Shift+← 焦点切换、Ctrl+Shift+Q 关 pane（状态栏 `pane i/n`）；Tab 条 `…` 打开命令面板。
  - **弹窗**：设置（外观/kubectl/终端与网络三个 tab，终端配色切 Dracula → 保存 → 重启生效，UI 仍 Paper 浅色；改回 `github-light`）；Ctrl+Shift+P 命令面板 + 过滤（Ctrl+V `kube` 过滤正常）；导入 kubeconfig；日志面板（demo 的 ca.crt 缺失时显示真实错误）；快捷键与手势帮助；Esc / 点遮罩关闭。
  - **终端**：输入输出（`echo MIN-OK; uname -a`）、连按 5 次回车、`seq 1 120` + 滚轮回滚与滚动条、鼠标选区 + Ctrl+Shift+C（剪贴板拿回 3 行原文）、Ctrl+Shift+V 粘贴并执行、`kubectl version --client`（v1.31.6 / Kustomize v5.4.2）、`exit` 关 tab 并切到前一个 tab。
  - **持久化 / 单实例**：重启恢复 3 个 tab + 最大化状态；重复启动第二个进程立即退出（单实例）；`kubeterm.exe --open demo` 在已有实例打开 demo tab。
  - **修复的 bug**：`47bd925` ① `content_rect()` 有 12/10 padding 后，窗口左/右/下 5px 的 resize 带落在 content 之外，`mouse_pressed` 的 `!content.contains(point) → return` 让 `resize_direction` 永远到不了（只剩上边缘能 resize）→ 在 early-return 里也调 `resize_direction`；四边 resize 重新验证通过。② 集群 PS1 的 `◆` 前缀在用户字体 `consola.ttf` 下是豆腐块 → 去掉 `◆`，保留 accent 色 `ctx (ns) $PWD # `。
  - **追加回归（同一次 2016 测试）**：Ctrl+Shift+T 新建 local tab → Ctrl+Shift+D 分屏；拖分隔线（840→600）比例生效；Ctrl+Tab 回绕切 tab；`seq 1 80` + Shift+PgUp 翻一页；滚轮在侧栏不误滚终端；多窗口拖标签（拖出到桌面 → 新窗口 Sessions(1)，再拖回 tab 条 → 合并 Sessions(5)，源窗口关闭）；Alt+F4 退出（进程 0）→ 计划任务重启恢复 5 个 tab 与窗口状态。本机 `cargo test` 73 通过、`cargo check --target x86_64-pc-windows-msvc` 通过。
  - 测试脚本里注意：Windows PowerShell 5.1 读 UTF-8 无 BOM 的 .ps1 会把中文当 ANSI 读坏（用 `[char]0xXXXX` 构造中文字符）；WScript.SendKeys 打字母会被微软拼音当成拼音组合（egui TextEdit 里显示 `ku'be` preedit，属正常 IME，不是 bug；用剪贴板 Ctrl+V 测过滤）。

- **按 `docs/ui/kubeterm-简约版.png` 线框再收口（2026-12-16，`47ed328`）**：用户把原线框再次发来，要求“按照这样极简风设计”。把上一版的暖纸+蓝 accent 改回线框的黑白细线极简：
  - theme：`window_bg/surface #FFFFFF`、text `#17181A`、muted `#5E6166`、faint `#979B9F`、border `#DCDDD9`、border_strong `#9A9E98`、divider `#E1E2DE`、tab_active `#FFFFFF`；**accent 从 `#1971C2` 改成墨黑 `#17181A`**（选中=墨黑描边）；env 彩色徽章从连接卡片移除（`EnvKind/env_kind` 删除）。
  - 侧栏 248px；section 标题 13px ink、计数 11.5；标题字标 `Kubeterm` 15.5 + `>_` 16 mono；tab 3px 方框 + 13px，active = 白底 + 墨黑描边 + 顶部 2px 墨线。
  - Sessions 副标题改为 `Cluster: <server>`（按 chip.name 找 connection → `config::kubeconfig_details` 的 server），与线框/连接卡一致；本地会话仍 `local shell`。
  - 2016 实机验证时遇到 `qwinsta` 显示 Session 2 = Disc、截图全透明（RDP 空转断开）：`tscon 2 /dest:console` 接回 console + Active 后截图恢复；另一次全屏白屏是 explorer 的 `ApplicationFrameWindow`(Edge 壳) 盖住，窗口枚举 + class name 定位。截图 `docs/screenshots/2026-12-16-minimal-wireframe-2016.png`。

## 已修过的坑（避免重踩）

- 渲染必须走 `grid.display_iter()`；直接 `grid[Line(i)]` 忽略 scroll 偏移。注意 `display_iter()` 给的 `point.line` 是真实网格行（回滚区为负数），视口行 = `line + display_offset`；旧 `Terminal::snapshot` 直接把 line 当行号并丢掉负数行，导致滚轮/滚动条回滚后画面不对，已在 `4c03d50` 修正。
- 选区：`alacritty_terminal::selection::Selection` 的 simple 选区里 start 用 `Side::Left`、end 用 `Side::Right` 才是两端都包含；反向拖动要先按网格点排序再构造，否则会差一列。选区锚在真实网格行上，滚动后仍跟着原内容走；渲染时 `CellData.selected` 在 canvas 里按反色高亮。
- 剪贴板：winit 没有剪贴板 API，Windows 上直接调 Win32 `CF_UNICODETEXT`（`src/clipboard.rs`）；`OpenClipboard` 可能被其它进程短暂占用，重试 10 次。粘贴多行只在终端未开 bracketed paste 时把 `\n` 转成 `\r`。
- 滚动条几何是纯函数（`src/layout.rs` 的 `scrollbar_geometry` / `scrollbar_offset`）：`history=0` 不显示，偏移 0=尾部、history=顶部；拖动时按 thumb 中心映射到 offset，测试覆盖尾部/顶部和夹取。
- 双击选词/三击选行：在 `WindowState` 记录上次左键时间、位置和连击数（≤500ms、≤4px 递增并按 1→2→3→1 循环）；双击用 `SelectionType::Semantic`、三击用 `SelectionType::Lines`；双击/三击后不进入拖动选区状态，避免鼠标微动把词/行选区改坏。`Selection::to_range` 负责语义展开和行展开，复制走同一套 `selection_to_string()`。
- 多窗口：winit 的鼠标事件按窗口分发，拖到别的窗口/窗口外后源窗口收不到释放；Windows 上在 `about_to_wait` 里轮询 `GetCursorPos` + `GetAsyncKeyState`（`src/pointer.rs`），跨窗口松手不会丢。跨窗口放下后源窗口 egui 没见到 release，下一帧要补一个 `Event::PointerGone`。
- 多窗口性能：pty 轮询（`pump`）从 `paint` 里拆出来，放在 `about_to_wait` 的 16ms 轮询里；只有活跃终端有新输出才请求重绘，否则每个窗口都会以 60fps 空转。
- softbuffer 会交回上一帧的像素，`egui_software_backend` 只把非透明形状混合上去、不会清屏 → 标签栏每帧必须先把背景清掉（`src/window.rs` 的 `bytes[..bar_px*w].fill(...)`），否则删 tab、移动 tab、拖拽幽灵都会留下残影（在 RDP 实测里发现并修掉，`41ab090`）。
- 标签命中判定是纯函数（`src/drag.rs` 的 `hit_test`）：窗口客户区矩形按物理像素、标签栏高度按各窗口 DPI 计算，最近聚焦/新建的窗口在顶层接收重叠落点。
- 分屏布局是纯树（`src/layout.rs`）：`Leaf(pane)` / `Split{orientation, ratio, first, second}`，几何按窗口本地物理像素计算；命中分隔线/焦点邻居/移除叶子折叠父 split 都有单测。每个 pane 有自己的 `Canvas` 和终端网格，布局变化时 `Canvas::resize` 复用字体和字形缓存（不重新解析字体）。切换焦点时旧 pane 的 `previous_screen` 置空强制全量重绘，否则旧光标会留在画布上。
- 分屏拖分隔线时窗口/终端尺寸在每一帧都变化，`Session::resize` 会反复调用 winpty `set_size`；winpty 重排重绘会把旧输出重复吐进终端模型（实测看到重复行），这是已知的 winpty resize 重绘问题，和窗口 resize 同源。已在 `session::io_loop` 合并 `Control::Resize` 并限制 ≤25 次/秒（`last_resize` 40ms），窗口连续缩窄实测已无重复行（`2026-12-15-resize-after.png`）；真实集群仍待复测。
- 日志 pod 列表在后台线程跑，`WindowState::pump` 轮询 mpsc 并在结果到达时返回 true 触发重绘；下载 kubectl 同样用后台线程 + 上传 channel，避免阻塞 UI。
- 布局恢复：`SavedSource` 只存连接 slug，`SavedNode` 只有 leaf/split(ratio)；启动时按 slug 找 `config::Connection`，每个 leaf 新起 session。保存用 `layout.toml.tmp` + rename，避免半截文件。
- 内嵌字体：`include_bytes!("../assets/NotoSansMonoCJKsc-Regular.otf")`（SIL OFL 1.1）；`Canvas::parse_font` 在 App 启动时解析一次，pane 用 `Arc<Font>` 共享。字体已子集到 GB2312（1.8MB）；如缺生僻字可从 commit `c7a42cf` 取回 16MB 完整版并用 `font=` 指定。
- 单实例命名管道：Windows 上 `ConnectNamedPipe` 在客户端抢在调用前连上会返回 0 且 `GetLastError()==183 (ERROR_PIPE_CONNECTED)`，要当作已连接处理；`App` 用 `EventLoop<InstanceMessage>::with_user_event()` 接收代理消息。
- 画布滚动优化 `Canvas::scrolled_by_one` 的比较方向必须与 `scroll_up_one_row` 的像素移动方向一致（新 `screen[i]` 对旧 `previous[i+1]`，最后一行重画）。旧代码比 `previous[i-1]`（下移），空白 shell 连按回车时逐行重复的 `~ #` 恰好满足 → 提示符被误滚走（只剩光标白块），`6840dfb` 修掉并补了回归测试。
- 终端按键编码现在是纯函数 `encode_key(&Key, ctrl, shift, alt)`（xterm 序列：F1-F4 `ESC O P..S`、F5-F12 `ESC[15~..24~`、修饰键用 `1;m` 参数、Alt 前缀 `ESC`），单测覆盖。
- `scroll_at_pointer`（滚轮按指针所在 pane）与 `scroll_focused_pane`（Shift+PageUp/Down）是两条路径，别混用。
- 画布/软缓冲按 BGRA 字节序解释，直接往 `[u8; 4]` 写 `[r,g,b,a]` 会红蓝交换（分屏焦点边框写了 `[64,118,190]`，实际显示橙色）。改颜色时按 BGRA 写。
- 排版按列不按字符（宽字符 2 列）。
- winpty：读管道到 EOF 会永久挂起（轮询 `PeekNamedPipe`）；子进程打印完立刻退出时最后一帧不冲（探针里停 1 秒）；环境块是替换不是合并（必须继承父进程环境）；默认 MSVC 构建缺 `vcruntime140.dll` → 必须 `+crt-static`。
- WinRM：`cmd.exe` 8191 字符限制（PSRP 传大文件）；Server 2016 的 PowerShell 默认不启用 TLS 1.2（下载 GitHub/dl.k8s.io 要显式设）。
- PowerShell 5 的 `Invoke-WebRequest -OutFile` 下载 58MB 的 kubectl 时会被进度 UI 拖到几十分钟 0 字节（看起来像 TLS/网络挂住）；必须加 `$ProgressPreference='SilentlyContinue'`（`8589c23`），加后 472ms 完成。
- 通过 WinRM 向服务器传 exe：pywinrm 的 `run_ps` 走 `powershell -encodedcommand`，脚本约 3KB 就超 8191 字符；改用 WinRM 协议 `send_command_input` 把原始二进制按 ≤64KB 分块写到 `[Console]::OpenStandardInput()`，服务器端 PowerShell `CopyTo` 落盘，6.7MB/113 块约十几秒，SHA256 校验一致。
- egui 自带字体没有中文 → 标签栏中文显示 □□；现在用内嵌 Noto Sans Mono CJK SC 加入 egui 的两个 font family（不再依赖目标机系统字体）。
- 空格在 winit 里是 `Key::Named(NamedKey::Space)`，不是 `Character`。
- 终端画布必须在 egui 之后铺？不：**先铺画布、再 egui 画在上层**，否则对话框被盖住。
- 窗口要自己居中，否则 Windows 会把它放到不可预期位置（1440×900 下出屏）。
- 终端敲 `kubectl` 报 not found：`session_env` 原先只有 `KUBECONFIG` + tools 目录，选的 kubectl 只在 `bin/kubectl/<version>/kubectl.exe`，不在 PATH。已改为把 kubectl 目录前置（D22）。
- 启动 app 时带一个黑色控制台窗口（console 子系统）→ `hide_console_window()` 隐藏；`--smoke` 仍可用。
- `frippery.org` 对 CI 返回 403 → busybox 已放进 `vendor/busybox64.exe`（GPLv2，来源见 `vendor/README.md`）。

## 怎么操作

**构建/测试**

```sh
cargo test                 # 57 个单测（macOS 也能跑）
cargo check --target x86_64-pc-windows-msvc   # 类型检查 Windows 后端
```

CI 在 push 到 main 时跑（`paths` 过滤器：`spike/**`、`src/**`、`Cargo.toml`、`Cargo.lock`、`vendor/**`、workflow）。产物：

- `product-bin` 分支：`kubeterm.exe`、`kubeterm.zip`、`build.log`
- artifact `kubeterm`（含 zip）

**绿色包布局**：

```
kubeterm.exe
winpty.dll  winpty-agent.exe
bin/busybox.exe
bin/kubectl/<version>/kubectl.exe
bin/tools/               ← PATH 前插，用户可自己丢 jq.exe 等
```

`bin_dir()` 规则（D20）：`%USERPROFILE%\.kubeterm\bin` 存在就用它，否则 exe 旁的 `bin/`。

**连接配置**：`%USERPROFILE%\.kubeterm\clusters\<slug>\` 下

```
connection.toml   name / context / namespace / kubectl
kubeconfig.yaml   集群 kubeconfig
```

会话启动时在旁边派生 `.session-<pid>.yaml`（钉住 context/namespace），原文件不动。

**服务器测试方式**（没有桌面时）：`kubeterm.exe --smoke`；要看 GUI 时用 RDP 会话里带 `/it` 的计划任务跑，截图用会话内的 PowerShell `CopyFromScreen`，再通过 WinRM 读回。

**测试服务器（2026-12-15 提供，阿里云 Windows Server 2016）**：IP/用户/密码不在仓库里，放在仓库根目录的 `.windowserver2016`（已在 `.gitignore` 忽略，不提交）。可直接用于 `--smoke`（WinRM）和 RDP 里的 GUI/拖标签实测。测试完成后建议改密或删除该文件。

**CI 读取**：仓库私有；本地曾用只读细粒度 token 读 Actions/artifact（文件 `.kubeterm-ci-token`，已 gitignore，**已清理**）。若需要，再生成一个 `Actions: read` 的短期限 token 即可；产出可直接用 `git fetch origin product-bin` 取，不需要 token。

## 还没做（下一步候选）

1. 真实集群上的 `kubectl exec -it` / vim 交互、resize 重绘（本轮连续窗口缩窄后 `seq 1 40` 已无重复行，但真实集群仍要复测）
2. 不同 DPI（≠100%）缩放下的跨窗口拖拽实测（目前只在 100% 缩放的 1440×900 RDP 里验证）
3. 终端中文剪贴板粘贴：chcp 65001 下显示 `????`，chcp 936 下变成 `治彩` 等错字（UTF-8 文件 `cat` 输出正常）；`set +o emacs` 无效，疑似 busybox-w32 在老 Windows Server 2016 上的 Unicode console input 限制（see busybox-w32 issue #386）；尚未解决
4. 公网 `dl.k8s.io` 下载按用户要求不测（本地 HTTP mirror 已验证完整流程）
5. 自动更新、签名、安装包（v1 暂不做）

## 不在本仓库里 / 需要留意

- 测试服务器的明文密码在本地 `.windowserver2016`（已被 gitignore），WinRM 安全组规则用完应撤销/改密；GitHub token 不在仓库里。
- `target/`、`.cargo/`、`.rustup/` 不进 git。
- 许可证：winpty（MIT）、BusyBox（GPLv2）、egui_software_backend（MIT/Apache-2.0）、Noto Sans Mono CJK SC（SIL OFL 1.1，见 `assets/OFL-NotoSansMonoCJK.txt`）；softwin 的窗口胶水是 AGPL，**不要**引入。
