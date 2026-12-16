# Kubeterm · Minimal Paper UI

参考目录里的 [简约版线框](kubeterm-简约版.png)（以及同名 SVG 与 Excalidraw 源文件），这一版把界面收敛成一张纸：**纸白底、墨黑字、1px 细线、一个克制的蓝色强调**。没有浮动岛、渐变、发光或活动栏；内容本身就是层级。

![Minimal Paper 主界面](../screenshots/2026-12-16-minimal-main.png)

## 1. 布局

| 区域 | 规则 |
|---|---|
| 标题栏 | 40px，左侧 `>_ Kubeterm` 字标，右侧自绘 caption；下方 1px 分隔线 |
| 侧栏 | 236px 暖纸色 `#F7F7F5`，上行 Sessions，下行 Connections，底部固定 SETTINGS |
| 会话 | 紧凑卡片（44px）：图标 + 名称 + `Cluster: <server>` / `local shell`；当前会话只有 1px 墨黑边 + 顶部 2px 墨线 |
| 连接 | 同样 44px 的卡片：K8S 图标 + 名称 + `Cluster: <server>`；选中项为墨黑边。按简约版线框：无彩色 env 徽章 |
| 工作区 | 白色终端；顶部 36px tab 条，底部 28px 状态条；没有 island padding/gutter |
| 状态条 | 左侧 `K8S <version>` · context · API server；右侧 `Ln, Col` · `UTF-8`（分屏时多一个 `pane i/n`） |
| 浮层 | 设置、新建标签、导入、日志、命令面板、快捷键仍保留，改成 6px 圆角的安静白纸弹窗 |

窗口完全无边框：标题栏空白处拖动/双击最大化，四边 5px 内缩放，caption 按钮不使用系统装饰。

## 2. 颜色与形状

| Token | 值 | 用途 |
|---|---|---|
| paper | `#FFFFFF` | 标题栏、侧栏、页面底 |
| surface | `#FFFFFF` | 终端、tab 条、弹窗、卡片 |
| ink | `#17181A` | 主要文字 |
| muted / faint | `#5E6166` / `#979B9F` | 次要与辅助信息 |
| hairline / strong | `#DCDDD9` / `#9A9E98` | 细线、卡片边、hover 边、侧栏分隔 |
| accent (墨黑) | `#17181A` | 当前 tab / session / connection 的墨黑描边、active tab 顶部 2px 线、主按钮 |
| accent soft | `#17181A` @ 22/255 | 当前 tab / chip 的浅墨底 |

- 全局圆角：输入框、按钮为 4px；tab 为 3px 方框；弹窗为 6px；终端区域为直角。
- 字号：正文 13px，标题栏 14px，卡片名称 12.5px，辅助信息 10–11px。侧栏标题用 muted 的小号文字 + faint 的计数，不抢终端内容。
- 不使用任何阴影作为主要层级；只有弹窗用很小、很淡的纸面投影。

完整的 token 定义与测试在 [src/theme.rs](../../src/theme.rs)：`Theme::from_scheme` 现在始终返回浅色 Paper chrome；终端 canvas / foreground / cursor / ANSI 仍由所选终端 scheme 决定。默认 scheme 改为 `github-light`，所以全新打开就是白色终端；在设置里仍可按需切换其他终端色板。

## 3. 信息架构

- 左侧不再是“活动栏 + 单页侧栏”，而是参考稿的 **Sessions 在上 / Connections 在下**。二者共用同一套选中蓝边；Sessions 按内容自适应高度，超过 42% 上限时显示 `+N more`，继续从命令面板搜索。
- 过滤框被移出侧栏。搜索和全部命令仍在 `Ctrl+Shift+P` 的命令面板：标签、连接、左右/上下分屏、导入 kubeconfig、日志、设置、快捷键、显示/隐藏侧栏、新建标签。
- `Ctrl+Shift+B` 收起/展开侧栏；收起后终端铺满。`Ctrl+F` 不再抢占终端内的前向搜索。
- tab 条右侧只保留 `+` 与 `…`；空白 tab 条仍可拖动窗口。其他动作从 `…` 打开命令面板完成。
- 每个连接的副标题使用 kubeconfig 中“当前 context 对应的 cluster.server”。这是 `config::kubeconfig_details` 从原有 kubeconfig 解析得到的新字段，不写回配置；读不到时退回 `context · namespace`。
- 默认窗口 1280×800 时，Sessions 根据数量自适应，Connections 最多占其余高度；放不下的连接会在底部提示 `+N more` 并从面板搜索，而不是撑破窗口。

## 4. 实现位置

- [src/theme.rs](../../src/theme.rs)：Paper token、`install` 的 egui 样式、终端 palette 保留。
- [src/window.rs](../../src/window.rs)：`paint_chrome`（标题栏 + tab 条）、`paint_sidebar`（Sessions/Connections/Footer）、`paint_workspace_status`（底栏）、`preview`（无窗口设计稿）。
- [src/config.rs](../../src/config.rs)：`kubeconfig_details` / `kubeconfig_server`。
- [src/schemes.rs](../../src/schemes.rs)：默认终端 scheme 改为 `github-light`。
- [src/icons.rs](../../src/icons.rs)：新增 Shield、Network 图标。

## 5. 无窗口设计稿

```sh
KUBETERM_UI_PREVIEW=1 cargo test preview::render_ui_preview_when_asked -- --nocapture
```

输出在 `target/ui-preview/*.ppm`。仓库内已转好的 PNG：

| | |
|---|---|
| ![主界面](../screenshots/2026-12-16-minimal-main.png) | ![分屏](../screenshots/2026-12-16-minimal-split.png) |
| 主界面：Sessions(3) / Connections(10) / 白色终端 | 分屏：焦点 pane 2px 蓝边，底部一个状态条 |
| ![设置](../screenshots/2026-12-16-minimal-settings.png) | ![命令面板](../screenshots/2026-12-16-minimal-palette.png) |
| 设置：Paper 弹窗，终端配色与界面主题解耦 | 命令面板 |
| ![深色终端 scheme](../screenshots/2026-12-16-minimal-dark-terminal.png) | |
| Tokyo Night 只改终端 canvas，外壳仍然是 Paper | |

## 6. 验证状态

- 本机 `cargo test`：73 个测试全部通过；`cargo fmt` 已格式化。
- 2026-12-16 按线框再收口：白底 + 墨黑 accent（去掉蓝 accent / 彩色 env 徽章）、Sessions 副标题 `Cluster: <server>`、tab 方框 + 2px 顶部墨线、`>_ Kubeterm` 字标 15.5；Server 2016 实机截图 `docs/screenshots/2026-12-16-minimal-wireframe-2016.png`。
- 本机 `KUBETERM_UI_PREVIEW=1 ...`：上述设计稿已重新生成。
- **尚未**在 Server 2016 RDP 会话中做实机验证；这一版的真实窗口拖动、缩放、分屏与对话框仍需在 Windows 上复核。
