# UI Design Specification: Modern Dark Floating-Island Desktop Client (Rust + egui)

## 1. Design Philosophy & Visual Grammar
- **Style**: Minimalist dark technical workspace ("Floating Island" layout). Distinct functional areas sit inside rounded dark containers separated by uniform 6–8px deep-canvas gutters rather than sharp 1px splitters.
- **Depth Hierarchy** (3 elevation tiers, no heavy drop shadows):
  1. `L0 Canvas` (`#0D1015`): Outer window background, custom titlebar background, inter-panel gutters.
  2. `L1 Island` (`#13161D`): Activity rail, Connection sidebar, Terminal pane, Status bar. All wrapped with `1.0px` hairline stroke (`#242934`) and `8.0px` corner radius.
  3. `L2 Elevated` (`#1E232D`): Selected connection card, active tab fill, hovered interactive surfaces, input background (`#181C24`).
- **Accent Strategy**: Low-saturation neutral dark surfaces paired with high-contrast semantic pills (Green/Amber/Blue) and a single primary accent (`#3B82F6`) for active navigation states.

## 2. Design Tokens

### 2.1 Color Palette (sRGB Hex)
| Token | Hex | Usage |
|---|---|---|
| `bg_canvas` | `#0D1015` | Window background, titlebar, panel gutters |
| `bg_island` | `#13161D` | Floating panel surfaces (rail, sidebar, status bar) |
| `bg_terminal` | `#11141A` | Terminal viewport surface |
| `bg_input` | `#181C24` | Filter/search box fill |
| `bg_hover` | `#1A1F28` | Hover state for list rows, icon buttons, inactive tabs |
| `bg_selected` | `#1E232D` | Selected connection card, active tab background |
| `border_island` | `#242934` | 1px outer stroke of every floating island |
| `border_subtle` | `#1F242E` | Internal hairline dividers (header bottom, tabbar bottom) |
| `border_strong` | `#2C3342` | Selected card border, input focus/default border |
| `text_primary` | `#E6EDF3` | App title, headings, active tab, terminal commands |
| `text_secondary` | `#8B949E` | Inactive tabs, status bar, connection context line |
| `text_muted` | `#636C78` | Version tag, placeholders, Pod counts/latency, cursor coords |
| `accent_primary` | `#3B82F6` | Active rail indicator (left bar), active tab top bar, K8s icon |
| `accent_prompt` | `#58A6FF` | Terminal prompt context `demo-ctx (kube-system)` |
| `sem_green_fg` | `#4ADE80` | `Prod`, `Running`, `Ready` pill text, connected dot (`#22C55E`) |
| `sem_green_bg` | `#143022` | Green pill fill |
| `sem_green_bd` | `#1F4D36` | Green pill 1px border |
| `sem_amber_fg` | `#F59E0B` | `Staging` pill text & status dot |
| `sem_amber_bg` | `#302413` | Amber pill fill |
| `sem_amber_bd` | `#523B1B` | Amber pill 1px border |
| `sem_blue_fg` | `#60A5FA` | `Testing` pill text & status dot (`#3B82F6`) |
| `sem_blue_bg` | `#152842` | Blue pill fill |
| `sem_blue_bd` | `#22416B` | Blue pill 1px border |

### 2.2 Spacing, Radius & Typography
- **Outer Window Padding**: `8px` (left/right/bottom), `0px` top (titlebar sits flush).
- **Inter-Island Gap**: `6px` horizontal and vertical.
- **Corner Radius**:
  - Floating islands: `8.0px`
  - Selected connection card: `8.0px`
  - Input box / small buttons: `6.0px`
  - Semantic badges (`Prod`, `Staging`, `Testing`): `6.0px` (compact pill)
  - Terminal inline status pills (`Running`, `Ready`): `4.0px`
- **Typography**:
  - UI Sans (must include CJK fallback, e.g., Inter + Noto Sans SC):
    - Title/Header: `13.5px` SemiBold
    - Body / Card Title / Tabs: `13.0px` Medium
    - Metadata / Status bar / Badges: `11.0px`–`11.5px` Regular
  - Monospace (e.g., JetBrains Mono / Cascadia Mono):
    - Terminal content: `13.0px`, line height `1.45`

## 3. Spatial Layout Hierarchy (egui Panel Mapping)

```text
+-----------------------------------------------------------------------------+
| [Icon] kubeterm v0.1.0                   [◧][◨][◫][⊞]     [—]   [□]   [×] |  <- TopBottomPanel::top (36px, bg_canvas)
+-----------------------------------------------------------------------------+
| +----+  +-----------------------+  +--------------------------------------+ |
| |┃[☸]|  | 连接 (3)   + ↻ ≡ ...  |  | [☸ demo - kube-system ×] [local ×] + | |
| | [≡]|  |-----------------------|  |--------------------------------------| |
| |    |  | [🔍 过滤连接... (Ctrl+F)]|  |                                      | |
| |    |  | +-------------------+ |  | ☸ demo-ctx (kube-system) ~ # kubectl | |
| |    |  | | v ☸ 生产集群 A [Prod]| |  | NAME        READY   STATUS         | |
| |    |  | |   ● cbc demo-ctx..| |  | coredns-... 1/1     [Running]        | |
| |    |  | |   14/14 Pods·22ms | |  | ...                                  | |
| |    |  | +-------------------+ |  |                                      | |
| |    |  | > ☸ 预发环境  [Staging]|  |                                      | |
| |    |  | > ☸ 测试集群  [Testing]|  +--------------------------------------+ |
| |    |  |                       |  +--------------------------------------+ |
| | [⚙]|  |                       |  | ● Connected: ...     UTF-8  Ln 24..  | |
| +----+  +-----------------------+  +--------------------------------------+ |
+-----------------------------------------------------------------------------+
  Rail     Resizable Sidebar          Central Workspace (Terminal + Status)
 (46px)    (default 250px)            (fills remaining width)
```

### Critical egui Implementation Rule for Floating Islands
Do NOT use default egui panel frames with full-bleed borders. Instead:
1. Paint outer panels (`TopBottomPanel`, `SidePanel`, `CentralPanel`) with `bg_canvas` (`#0D1015`) and zero stroke, applying `inner_margin` to form the `6px–8px` gutters.
2. Inside each panel's closure, wrap the actual content in `island_frame()` (`fill: bg_island`, `stroke: 1.0px border_island`, `corner_radius: 8.0`).
3. This preserves `SidePanel::resizable(true)` native drag-resizing while rendering rounded islands.

## 4. Component Specifications

### 4.1 Custom Titlebar (`TopBottomPanel::top`, height `36px`)
- Window must disable OS native decorations (`with_decorations(false)`).
- Empty middle region acts as drag handle (`ViewportCommand::StartDrag` on drag, toggle maximize on double-click).
- Left: `16px` app icon + `kubeterm` (`text_primary`, bold) + `v0.1.0` (`text_muted`, `11.5px`).
- Right: 4 layout toggle icon buttons (`24x24px`, `bg_hover` on hover) + `12px` spacer + window controls (`—`, `□`, `×`; `×` hovers red `#E5484D`).

### 4.2 Far-Left Activity Rail (`SidePanel::left`, fixed width `46px` + gutter)
- Vertical stack inside `island_frame()`.
- Top section: Primary view icons (`20px` glyphs inside `36x36px` hit areas).
  - **Active state**: Draw a `3px × 20px` vertical rounded pill (`accent_primary`) flush against the left edge of the rail; icon tint `text_primary`.
  - **Inactive state**: Icon tint `text_secondary`; hover tint `text_primary` + subtle `bg_hover` rounded rect.
- Bottom section (pinned via `ui.with_layout(Layout::bottom_up(...))`): Settings gear icon.

### 4.3 Connection Sidebar (`SidePanel::left`, resizable `210px..360px`, default `250px`)
- **Header (`height: 36px`, padding `10px 12px`)**: Left `连接 (N)` (`13.5px` bold), right 4 ghost icon buttons (`+`, refresh, sort, overflow `...`). Bottom `1px` `border_subtle` divider.
- **Filter Box (margin `10px 10px 8px 10px`, height `30px`)**: `bg_input` fill, `1px` `border_strong` stroke, `6px` radius. Left funnel icon, single-line borderless `TextEdit` with hint `过滤连接... (Ctrl+F)`, right filter-options icon.
- **Connection Card List (`ScrollArea::vertical`, padding `0 8px 8px 8px`, item spacing `4px`)**:
  - **Selected Card**: `bg_selected` fill, `1px` `border_strong` stroke, `8px` radius, padding `10px`.
  - **Unselected Card**: Transparent fill (hover `bg_hover`), no stroke, `8px` radius, padding `10px`.
  - **Card Anatomy (3 rows)**:
    1. Horizontal row: Disclosure chevron (`v` / `>`, `12px`, `text_muted`) + K8s icon (`14px`) + Cluster Name (`13px` bold, `text_primary`) + right-aligned semantic badge (`Prod` / `Staging` / `Testing`).
    2. Indented row (`+20px` left): `6px` status dot + context/namespace string (`11.5px`, `text_secondary`).
    3. Indented row (`+20px` left): Telemetry string e.g. `14/14 Pods · 22ms` (`11px`, `text_muted`).

### 4.4 Right Workspace (`CentralPanel`)
Split vertically inside the right column:
1. **Bottom Status Bar Island** (allocate first via `TopBottomPanel::bottom` nested inside `CentralPanel`, height `28px`, top gutter `6px`):
   - `island_frame()`, horizontal padding `12px`.
   - Left: Green dot (`#22C55E`) + `Connected: <ctx>` + `Shell: <shell>` + `K8s: <ver>` (`11.5px`, `text_secondary`, `14px` spacing).
   - Right: `UTF-8` + `Ln X, Col Y` (`11.5px`, `text_muted`).
2. **Main Terminal Island** (fills remaining area):
   - **Tab Bar (`height: 36px`, bottom `1px` `border_subtle`)**:
     - Left: Scrollable tab strip.
       - **Active Tab**: Fill `bg_selected` (or merges smoothly with `bg_terminal`), top `2px` accent bar (`accent_primary`) spanning tab width, icon + title (`text_primary`) + close `×`.
       - **Inactive Tab**: Transparent fill (hover `bg_hover`), icon + title (`text_secondary`) + close `×`, subtle vertical `1px` separator (`border_subtle`) between tabs.
     - Right: `+` (new tab), split-pane toggle, `...` menu.
   - **Terminal Viewport (`bg_terminal`, padding `14px 16px`)**:
     - Monospace font (`13px`).
     - Prompt prefix: Icon + context (`accent_prompt`) + `~ #` (`text_secondary`) + command (`text_primary`).
     - Optional semantic highlighter: Matches known K8s status tokens (`Running`, `Ready`) and renders them as inline rounded pills (`sem_green_bg` + `sem_green_fg`, `4px` radius).

## 5. Implementation Constraints & Checklist for AI Agent
1. **CJK Fonts & Icons**: `egui` default fonts do NOT include CJK glyphs. You MUST inject a CJK font (e.g., `NotoSansSC-Regular.otf` or system font via `font-kit`) into `ctx.set_fonts(...)` and configure a monospace font (`JetBrains Mono` / `Cascadia Mono`). Use `egui-phosphor` or `egui_extras` SVG loader for icons.
2. **Borderless Window Drag & Resize**: When `.with_decorations(false)` is enabled, implement `ViewportCommand::StartDrag` on the titlebar empty area and `ViewportCommand::BeginResize(...)` on the 4–6px outer window edges/corners (or use transparent native titlebar on macOS).
3. **Terminal Backend Decoupling**: Keep terminal rendering decoupled from the UI shell. Use `LayoutJob` for static/log placeholders if no PTY/VT100 backend (`alacritty_terminal`, `portable-pty`, `vt100`) is attached yet.
4. **No Floating Status Artifacts**: Ensure every inline status pill (`Running`, `Ready`) is strictly aligned with its corresponding table row.
5. **egui Version Compatibility**: Check `Cargo.toml` before writing code. Use `CornerRadius` and `Margin::same(i8)` for `egui >= 0.31`, or `Rounding` and `Margin::same(f32)` for `egui <= 0.30`. Do not upgrade dependencies without explicit permission.