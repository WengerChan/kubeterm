# KubeTerm v5.0 — Windows 极简风格轻量级 Kubernetes 交互式终端

基于 Go 1.23+（零 CGO）、Windows ConPTY、`busybox64u.exe` 与原生 Direct3D 11（2-Pass 实例化渲染 + Gamma 1.45 字形锐化混合 + WARP 软件回退）构建的极简风格 Kubernetes 终端桌面应用。

## v5.0 核心升级

- **极简主界面重构**：
  - **标签栏**：激活标签采用清晰蓝色边框标记（`#3B82F6`），右侧固定保留 `+` 会话启动器与 `⚙ SETTINGS` 按钮，标签溢出时在最末可见标签右缘叠加线性渐变虚化遮罩。
  - **终端区与提示符**：`assets/init.sh` 默认提示符升级为 `<当前目录> -> `（如 `~ -> `），右侧提供垂直回溯滚动滑块，保留分屏、搜索、日志跟随与 `kubectl edit`（`vi.exe` 自动自愈）全链路能力。
  - **4 + 2 底栏状态栏**：左侧实时显示当前聚焦会话的 `K8S <版本>`、`Context`、`Namespace` 与集群 `Server URL`（未绑定集群时降级显示 `Local Shell`）；右侧实时显示 1-based 光标位置 `Ln x, Col y` 与 `UTF-8` 编码。
- **极简风格设置界面（4 大主模块）**：
  - **会话**：卡片列表展示会话名称、`Context`、`Kubectl` 与 `工作目录`，提供 `OPEN`（直接回主界面新建并激活标签页）、`MODIFY` 与 `DELETE`（二次确认）；新增/修改表单精简为标准 5 行（会话名称、Context、Kubectl、Namespace、工作目录 + `浏览...`）。
  - **Context**：支持 YAML/JSON 文件导入与剪贴板导入（自动归档外部证书至 `certs/`）、行内改名、5 秒超时的异步 `TEST` 探测（成功显示 `OK`、失败显示 `Error` 并在 1 秒后自动恢复 `TEST`）以及带受影响会话数提示的 `DELETE`。
  - **Kubectl**：支持 `修改路径`、`重新扫描`（同时扫描 `Current Path` 与系统 `PATH`，按 `(size, mtime)` 缓存 64 位小写 `sha256`）与严格校验版 `导入EXE`（执行 `kubectl version --client`，无法识别版本则直接阻止导入）；点击 `Current Path` 可直接打开资源管理器，支持安全删除受管目录内的 `kubectl.exe`。
  - **外观与通用**：左侧二级子导航分为「外观」（`Dracula`/`Tokyo Night`/`Catppuccin Mocha`/`One Dark`/`GitHub Light`/`Paper` + `Live View` 实时终端预览 + 字体/字号双卡片）与「通用设置」（精准 5 项即时生效开关：Gamma 1.45 锐化、K8S 状态高亮、光标闪烁、选中自动复制、多行粘贴二次确认）。
