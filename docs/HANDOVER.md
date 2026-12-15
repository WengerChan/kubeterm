# kubeterm 交接状态（2026-12-15）

> 这份文档是给"没有聊过天"的人或下一次会话看的。读完它 + `design.md` + `spike/SPIKE.md` 就能接上。
> 细节在 `docs/design.md`（决策与风险）、`spike/SPIKE.md`（三项可行性验证的证据）。

## 一句话

Windows Server 2016 上的 kubectl 客户端：终端优先，单进程单主窗口、标签页；每个 tab 是一个集群会话（`KUBECONFIG` 钉住 context/namespace），或本机 shell，或日志跟随；绿色 zip 解压即用。

## 当前状态

| 事项 | 状态 |
|---|---|
| 设计决策 D1–D21 | 已确认，见 `design.md` |
| P1 VT 解析 | ✅ 通过 |
| P2 winpty 真 TTY | ✅ 在 Server 2016 build 14393 上通过（含 session 0） |
| P3 渲染性能 | ✅ 通过：CPU 光栅 + 终端画布，60fps 刷屏 CPU 43% |
| 产品骨架 | ✅ 可运行：pty / term / config / session / canvas / window loop / logs / dialogs |
| 单元测试 | 20 个（config、logs、term、canvas 调色板），`cargo test` 不需要 Windows |
| CI | `probe` / `checks` / `product` 三个 job，全绿；`product-bin` 分支发布 `kubeterm.exe` 和 `kubeterm.zip` |

## 在 Server 2016 上验证过的（2026-12-15）

- `kubeterm.exe --smoke`（WinRM session 0）：winpty + busybox + 终端模型，`uname -a` 输出正确。
- GUI（RDP session 2）：窗口居中、tab 栏、终端画布、键盘输入（含空格）、中文字体、`+`/`导入`/`日志` 对话框。
- 集群 tab：`demo · kube-system — kubeterm`；`echo $KUBECONFIG` 指向 `.session-<pid>.yaml`，`cat` 出来 `current-context`、`namespace` 已改，相对证书路径保留。
- 截图在 `docs/screenshots/`。

## 已修过的坑（避免重踩）

- 渲染必须走 `grid.display_iter()`；直接 `grid[Line(i)]` 忽略 scroll 偏移。
- 排版按列不按字符（宽字符 2 列）。
- winpty：读管道到 EOF 会永久挂起（轮询 `PeekNamedPipe`）；子进程打印完立刻退出时最后一帧不冲（探针里停 1 秒）；环境块是替换不是合并（必须继承父进程环境）；默认 MSVC 构建缺 `vcruntime140.dll` → 必须 `+crt-static`。
- WinRM：`cmd.exe` 8191 字符限制（PSRP 传大文件）；Server 2016 的 PowerShell 默认不启用 TLS 1.2（下载 GitHub/dl.k8s.io 要显式设）。
- egui 自带字体没有中文 → 标签栏中文显示 □□；已把系统 CJK 字体加进 egui 的两个 font family。
- 空格在 winit 里是 `Key::Named(NamedKey::Space)`，不是 `Character`。
- 终端画布必须在 egui 之后铺？不：**先铺画布、再 egui 画在上层**，否则对话框被盖住。
- 窗口要自己居中，否则 Windows 会把它放到不可预期位置（1440×900 下出屏）。
- `frippery.org` 对 CI 返回 403 → busybox 已放进 `vendor/busybox64.exe`（GPLv2，来源见 `vendor/README.md`）。

## 怎么操作

**构建/测试**

```sh
cargo test                 # 20 个单测（macOS 也能跑）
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

**服务器测试方式**（没有桌面时）：`kubeterm.exe --smoke`；要看 GUI 时用 RDP 会话里带 `/it` 的计划任务跑，截图用会话内的 PowerShell `CopyFromScreen`，再通过 WinRM 读回。测试服务器和凭据在会话里给过，已按要求清理；下次测试前请确认 IP/密码是否仍有效。

**CI 读取**：仓库私有；本地曾用只读细粒度 token 读 Actions/artifact（文件 `.kubeterm-ci-token`，已 gitignore，**已清理**）。若需要，再生成一个 `Actions: read` 的短期限 token 即可；产出可直接用 `git fetch origin product-bin` 取，不需要 token。

## 还没做（下一步候选）

1. 多窗口 + Chrome 式拖标签（现在单窗口多 tab；拖拽命中判定要自己做）
2. 分屏 pane（现在一个 tab 一个 pane）
3. 选中 / 复制粘贴 / 滚动条
4. 日志面板的 pod 选择器（现在是输入框 + selector 解析；解析只在单测验过）
5. 会话状态栏（连接 · context · namespace · kubectl 版本）与 tab 颜色条（D16 只做了标题）
6. 内嵌 CJK 等宽字体（当前终端 CJK 走系统字体回退）
7. 真实集群上的 `kubectl exec -it` / vim 交互、resize 重绘
8. 自动更新、签名、安装包（v1 暂不做）

## 不在本仓库里 / 需要留意

- 测试服务器的明文密码、WinRM 安全组规则、GitHub token 都应撤销；仓库里不含它们。
- `target/`、`.cargo/`、`.rustup/` 不进 git。
- 许可证：winpty（MIT）、BusyBox（GPLv2）、egui_software_backend（MIT/Apache-2.0）；softwin 的窗口胶水是 AGPL，**不要**引入。
