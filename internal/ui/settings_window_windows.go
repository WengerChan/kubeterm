//go:build windows

package ui

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"

	"kubeterm/internal/config"
	"kubeterm/internal/kube"
)

const (
	wmGetMinMaxInfo         = 0x0024
	wmAppSettingsTestResult = 0x8010
	swRestore               = 9
	srccopy                 = 0x00CC0020
	dtLeft                  = 0x00000000
	dtCenter                = 0x00000001
	dtRight                 = 0x00000002
	dtVCenter               = 0x00000004
	dtSingleLine            = 0x00000020
	transparentBkMode       = 1
)

var (
	gdi32DLL                = windows.NewLazySystemDLL("gdi32.dll")
	procBeginPaint          = user32DLL.NewProc("BeginPaint")
	procEndPaint            = user32DLL.NewProc("EndPaint")
	procInvalidateRect      = user32DLL.NewProc("InvalidateRect")
	procDestroyWindow       = user32DLL.NewProc("DestroyWindow")
	procSetForegroundWindow = user32DLL.NewProc("SetForegroundWindow")
	procFillRect            = user32DLL.NewProc("FillRect")
	procDrawTextW           = user32DLL.NewProc("DrawTextW")
	procCreateCompatibleDC  = gdi32DLL.NewProc("CreateCompatibleDC")
	procDeleteDC            = gdi32DLL.NewProc("DeleteDC")
	procCreateCompatibleBmp = gdi32DLL.NewProc("CreateCompatibleBitmap")
	procSelectObject        = gdi32DLL.NewProc("SelectObject")
	procDeleteObject        = gdi32DLL.NewProc("DeleteObject")
	procBitBlt              = gdi32DLL.NewProc("BitBlt")
	procCreateSolidBrush    = gdi32DLL.NewProc("CreateSolidBrush")
	procSetTextColor        = gdi32DLL.NewProc("SetTextColor")
	procSetBkMode           = gdi32DLL.NewProc("SetBkMode")
	procCreateFontW         = gdi32DLL.NewProc("CreateFontW")
)

type paintStruct struct {
	HDC         uintptr
	FErase      int32
	RcPaint     winRect
	FRestore    int32
	FIncUpdate  int32
	RgbReserved [32]byte
}

type minMaxInfo struct {
	PtReserved     winPoint
	PtMaxSize      winPoint
	PtMaxPosition  winPoint
	PtMinTrackSize winPoint
	PtMaxTrackSize winPoint
}

type hitAction struct {
	rect    winRect
	onClick func()
}

type contextChoice struct {
	clusterSlug string
	clusterName string
	server      string
	contextName string
	defaultNS   string
}

type testState struct {
	label string // "", "...", "OK", "Error"
	detail string
}

type settingsWindow struct {
	app           *appState
	hwnd          uintptr
	activeTab     int // v5.0: 0=会话, 1=Context, 2=Kubectl, 3=外观与通用
	appearanceSub int // 0=外观, 1=通用设置
	original      config.Settings
	draft         config.Settings
	hits          []hitAction

	// Inline text-input focus routing ("ses_name", "ses_ns", "ses_wd", "clu_rename")
	focusedInput string

	// Tab 0: 会话 (Section 5.3 — exact 5-field form)
	sessions           []config.SessionProfile
	sessionFormOpen    bool
	sessionForm        config.SessionProfile
	sessionStatusMsg   string
	confirmDeleteSesID string

	// Tab 1: Context (Section 5.4)
	clusters          []config.ClusterInfo
	clusterStatusMsg  string
	renamingSlug      string
	renameDraft       string
	confirmDeleteSlug string

	// Tab 2: Kubectl (Section 5.5)
	discoveredBins    []config.DiscoveredKubectl
	kubectlStatus     string
	confirmDeleteKube string

	// Async TEST state per cluster slug (5s timeout, 1s OK/Error auto-reset)
	asyncMu    sync.Mutex
	testStates map[string]testState
}

var activeSettingsWin *settingsWindow

// openSettingsWindow opens or focuses the minimalist v5.0 Settings View.
func (app *appState) openSettingsWindow() {
	if activeSettingsWin != nil && activeSettingsWin.hwnd != 0 {
		procShowWindow.Call(activeSettingsWin.hwnd, swRestore)
		procSetForegroundWindow.Call(activeSettingsWin.hwnd)
		return
	}

	draft := cloneSettings(app.cfg.Settings)
	if draft.FontFamily == "" {
		draft.FontFamily = "Consolas"
	}
	sessions, _ := config.LoadSessions("")
	clusters := config.LoadClustersV4("")
	bins := config.ScanKubectlBinaries(app.cfg.AppDir, draft.KubectlDir, draft.KubectlSearchDirs)

	sw := &settingsWindow{
		app:            app,
		activeTab:      0,
		appearanceSub:  0,
		original:       cloneSettings(app.cfg.Settings),
		draft:          draft,
		sessions:       sessions,
		clusters:       clusters,
		discoveredBins: bins,
		testStates:     make(map[string]testState),
	}
	activeSettingsWin = sw

	hInst, _, _ := procGetModuleHandleW.Call(0)
	className, _ := windows.UTF16PtrFromString("KubeTermSettingsWindowV5")
	title, _ := windows.UTF16PtrFromString("Kubeterm — SETTINGS")

	wc := wndClassExW{
		CbSize:        uint32(unsafe.Sizeof(wndClassExW{})),
		LpfnWndProc:   syscall.NewCallback(settingsWndProc),
		HInstance:     hInst,
		LpszClassName: className,
	}
	procRegisterClassExW.Call(uintptr(unsafe.Pointer(&wc)))

	scale := app.uiScale()
	w := int32(940 * scale)
	h := int32(640 * scale)

	hwnd, _, _ := procCreateWindowExW.Call(
		0,
		uintptr(unsafe.Pointer(className)),
		uintptr(unsafe.Pointer(title)),
		wsOverlappedWindow|wsVisible,
		cwUseDefault, cwUseDefault,
		uintptr(w), uintptr(h),
		0, 0, hInst, 0,
	)
	if hwnd == 0 {
		activeSettingsWin = nil
		return
	}
	sw.hwnd = hwnd
	enableFileDrop(hwnd)
	procShowWindow.Call(hwnd, swShow)
	procUpdateWindow.Call(hwnd)
}

func cloneSettings(s config.Settings) config.Settings {
	cp := s
	cp.DangerKeywords = append([]string(nil), s.DangerKeywords...)
	cp.Clusters = append([]config.ClusterProfile(nil), s.Clusters...)
	cp.KubectlSearchDirs = append([]string(nil), s.KubectlSearchDirs...)
	return cp
}

func settingsWndProc(hwnd uintptr, msg uint32, wParam, lParam uintptr) uintptr {
	sw := activeSettingsWin
	if sw == nil {
		r, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
		return r
	}

	switch msg {
	case wmEraseBkgnd:
		return 1

	case wmGetMinMaxInfo:
		mmi := (*minMaxInfo)(unsafe.Pointer(lParam))
		scale := sw.app.uiScale()
		mmi.PtMinTrackSize.X = int32(780 * scale)
		mmi.PtMinTrackSize.Y = int32(540 * scale)
		return 0

	case wmDropFiles:
		dropped := queryDroppedFile(wParam)
		if dropped != "" {
			sw.activeTab = 1
			sw.importClusterFromFile(dropped)
			procInvalidateRect.Call(hwnd, 0, 0)
		}
		return 0

	case wmPaint:
		sw.paint(hwnd)
		return 0

	case wmAppSettingsTestResult:
		procInvalidateRect.Call(hwnd, 0, 0)
		return 0

	case wmLButtonDown:
		x := int32(int16(lParam & 0xFFFF))
		y := int32(int16((lParam >> 16) & 0xFFFF))
		sw.focusedInput = ""
		for _, h := range sw.hits {
			if x >= h.rect.Left && x <= h.rect.Right && y >= h.rect.Top && y <= h.rect.Bottom {
				if h.onClick != nil {
					h.onClick()
				}
				break
			}
		}
		procInvalidateRect.Call(hwnd, 0, 0)
		return 0

	case wmKeyDown:
		vk := uint32(wParam)
		if vk == 0x1B { // Esc returns to main terminal view (Section 3 Delta #1)
			if sw.focusedInput != "" {
				sw.focusedInput = ""
				procInvalidateRect.Call(hwnd, 0, 0)
				return 0
			}
			sw.returnToMain()
			return 0
		}
		if sw.focusedInput != "" {
			if vk == 0x08 {
				sw.editFocusedText(func(s string) string {
					r := []rune(s)
					if len(r) > 0 {
						return string(r[:len(r)-1])
					}
					return s
				})
				procInvalidateRect.Call(hwnd, 0, 0)
				return 0
			}
			ks, _, _ := procGetKeyState.Call(uintptr(vkControl))
			ctrlDown := (uint16(ks) & 0x8000) != 0
			if ctrlDown && vk == 'V' {
				clip := strings.TrimSpace(strings.ReplaceAll(getClipboardText(hwnd), "\r\n", " "))
				if clip != "" {
					sw.editFocusedText(func(s string) string { return s + clip })
					procInvalidateRect.Call(hwnd, 0, 0)
				}
				return 0
			}
		}
		return 0

	case wmChar:
		if sw.focusedInput != "" {
			ch := rune(wParam)
			if ch >= 0x20 && ch != 0x7F {
				sw.editFocusedText(func(s string) string { return s + string(ch) })
				procInvalidateRect.Call(hwnd, 0, 0)
			}
			return 0
		}
		return 0

	case wmClose:
		procDestroyWindow.Call(hwnd)
		return 0

	case wmDestroy:
		activeSettingsWin = nil
		return 0
	}

	r, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
	return r
}

func (sw *settingsWindow) editFocusedText(fn func(string) string) {
	switch sw.focusedInput {
	case "ses_name":
		sw.sessionForm.Name = fn(sw.sessionForm.Name)
	case "ses_ns":
		sw.sessionForm.Namespace = fn(sw.sessionForm.Namespace)
	case "ses_wd":
		sw.sessionForm.WorkDir = fn(sw.sessionForm.WorkDir)
	case "clu_rename":
		sw.renameDraft = fn(sw.renameDraft)
	}
}

func (sw *settingsWindow) returnToMain() {
	procDestroyWindow.Call(sw.hwnd)
	if sw.app != nil && sw.app.hwnd != 0 {
		procSetForegroundWindow.Call(sw.app.hwnd)
	}
}

func (sw *settingsWindow) applyAndPersistSettings() {
	sw.app.cfg.Settings = cloneSettings(sw.draft)
	_ = config.SaveSettings(sw.draft)
	sw.app.applySettingsLive(sw.draft)
}

func (sw *settingsWindow) allContextChoices() []contextChoice {
	var out []contextChoice
	for _, cl := range sw.clusters {
		for _, ctxName := range cl.Contexts {
			ns := cl.DefaultNamespaces[ctxName]
			if ns == "" {
				ns = "default"
			}
			out = append(out, contextChoice{
				clusterSlug: cl.Slug,
				clusterName: cl.Name,
				server:      cl.Server,
				contextName: ctxName,
				defaultNS:   ns,
			})
		}
	}
	return out
}

func (sw *settingsWindow) importClusterFromFile(path string) {
	data, err := os.ReadFile(path)
	if err != nil {
		sw.clusterStatusMsg = "读取文件失败: " + err.Error()
		return
	}
	ci, err := config.ImportKubeconfigToClusters("", string(data), filepath.Dir(path))
	if err != nil {
		sw.clusterStatusMsg = "导入失败: " + err.Error()
		return
	}
	sw.clusters = config.LoadClustersV4("")
	sw.clusterStatusMsg = fmt.Sprintf("✓ 已归档 Context「%s」(%s)", ci.Name, ci.Server)
}

func (sw *settingsWindow) importClusterFromClipboard() {
	raw := strings.TrimSpace(getClipboardText(sw.hwnd))
	if raw == "" {
		sw.clusterStatusMsg = "剪贴板为空，请先复制有效的 kubeconfig YAML/JSON 内容"
		return
	}
	ci, err := config.ImportKubeconfigToClusters("", raw, "")
	if err != nil {
		sw.clusterStatusMsg = "剪贴板解析失败: " + err.Error()
		return
	}
	sw.clusters = config.LoadClustersV4("")
	sw.clusterStatusMsg = fmt.Sprintf("✓ 已从剪贴板归档 Context「%s」", ci.Name)
}

func (sw *settingsWindow) rescanKubectlAsync() {
	sw.kubectlStatus = "正在扫描目录与 PATH 并计算 SHA-256..."
	exeDir := sw.app.cfg.AppDir
	primary := sw.draft.KubectlDir
	extras := append([]string(nil), sw.draft.KubectlSearchDirs...)
	go func() {
		bins := config.ScanKubectlBinaries(exeDir, primary, extras)
		sw.asyncMu.Lock()
		sw.discoveredBins = bins
		sw.kubectlStatus = fmt.Sprintf("扫描完成：共识别 %d 个 kubectl 版本", len(bins))
		sw.asyncMu.Unlock()
		if sw.hwnd != 0 {
			procPostMessageW.Call(sw.hwnd, wmAppSettingsTestResult, 0, 0)
		}
	}()
}

func (sw *settingsWindow) addHit(r winRect, fn func()) {
	sw.hits = append(sw.hits, hitAction{rect: r, onClick: fn})
}

func (sw *settingsWindow) paint(hwnd uintptr) {
	var ps paintStruct
	hdc, _, _ := procBeginPaint.Call(hwnd, uintptr(unsafe.Pointer(&ps)))
	if hdc == 0 {
		return
	}
	defer procEndPaint.Call(hwnd, uintptr(unsafe.Pointer(&ps)))

	var rc winRect
	procGetClientRect.Call(hwnd, uintptr(unsafe.Pointer(&rc)))
	w := rc.Right - rc.Left
	h := rc.Bottom - rc.Top
	if w <= 0 || h <= 0 {
		return
	}

	memDC, _, _ := procCreateCompatibleDC.Call(hdc)
	bmp, _, _ := procCreateCompatibleBmp.Call(hdc, uintptr(w), uintptr(h))
	oldBmp, _, _ := procSelectObject.Call(memDC, bmp)
	defer func() {
		procSelectObject.Call(memDC, oldBmp)
		procDeleteObject.Call(bmp)
		procDeleteDC.Call(memDC)
	}()

	scale := sw.app.uiScale()
	s := func(v float32) int32 { return int32(v * scale) }
	tok := DefaultUITokens()

	fontFace, _ := windows.UTF16PtrFromString("Microsoft YaHei UI")
	monoFace, _ := windows.UTF16PtrFromString("Consolas")
	fontReg, _, _ := procCreateFontW.Call(uintptr(uint32(-s(14))), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, uintptr(unsafe.Pointer(fontFace)))
	fontBold, _, _ := procCreateFontW.Call(uintptr(uint32(-s(17))), 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, uintptr(unsafe.Pointer(fontFace)))
	fontLarge, _, _ := procCreateFontW.Call(uintptr(uint32(-s(24))), 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 5, 0, uintptr(unsafe.Pointer(monoFace)))
	fontMono, _, _ := procCreateFontW.Call(uintptr(uint32(-s(13))), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, uintptr(unsafe.Pointer(monoFace)))
	oldFont, _, _ := procSelectObject.Call(memDC, fontReg)
	defer func() {
		procSelectObject.Call(memDC, oldFont)
		procDeleteObject.Call(fontReg)
		procDeleteObject.Call(fontBold)
		procDeleteObject.Call(fontLarge)
		procDeleteObject.Call(fontMono)
	}()
	procSetBkMode.Call(memDC, transparentBkMode)

	sw.hits = sw.hits[:0]
	fillSolid(memDC, rc, tok.WindowBg)

	topH := s(38)
	sideW := s(185)

	// Top Bar: Kubeterm + SETTINGS + Back button (Section 5.2)
	fillSolid(memDC, winRect{0, 0, w, topH}, tok.SurfaceSubtle)
	fillSolid(memDC, winRect{0, topH - 1, w, topH}, tok.BorderDefault)
	procSelectObject.Call(memDC, fontBold)
	drawText(memDC, ">_ Kubeterm", winRect{s(14), 0, s(150), topH}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
	procSelectObject.Call(memDC, fontReg)
	drawText(memDC, "⚙ SETTINGS", winRect{s(155), 0, s(280), topH}, tok.AccentBlue, dtLeft|dtVCenter|dtSingleLine)

	backBtn := winRect{w - s(135), s(6), w - s(14), topH - s(6)}
	drawBorderedBtn := func(r winRect, label string, bg, border, fg uint32, fn func()) {
		fillSolid(memDC, r, border)
		inner := winRect{r.Left + 1, r.Top + 1, r.Right - 1, r.Bottom - 1}
		fillSolid(memDC, inner, bg)
		drawText(memDC, label, inner, fg, dtCenter|dtVCenter|dtSingleLine)
		sw.addHit(r, fn)
	}
	drawCard := func(r winRect, bg, border uint32) {
		fillSolid(memDC, r, border)
		fillSolid(memDC, winRect{r.Left + 1, r.Top + 1, r.Right - 1, r.Bottom - 1}, bg)
	}
	drawInput := func(r winRect, fieldID, value, placeholder string) {
		bCol := tok.BorderDefault
		if sw.focusedInput == fieldID {
			bCol = tok.AccentBlue
		}
		drawCard(r, tok.InputBg, bCol)
		txt := value
		fg := tok.TextPrimary
		if txt == "" {
			txt = placeholder
			fg = tok.TextMuted
		}
		if sw.focusedInput == fieldID {
			if value == "" {
				txt = "|"
				fg = tok.AccentBlue
			} else {
				txt = value + "|"
			}
		}
		drawText(memDC, " "+txt, r, fg, dtLeft|dtVCenter|dtSingleLine)
		idCopy := fieldID
		sw.addHit(r, func() { sw.focusedInput = idCopy })
	}

	drawBorderedBtn(backBtn, "← 返回终端", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, sw.returnToMain)

	// Left Main Navigation (4 items per Section 5.2)
	fillSolid(memDC, winRect{0, topH, sideW, h}, tok.SurfaceSubtle)
	fillSolid(memDC, winRect{sideW - 1, topH, sideW, h}, tok.BorderDefault)
	navItems := []string{"▤  会话", "◎  Context", "⌘  Kubectl", "◐  外观与通用"}
	for i, label := range navItems {
		nr := winRect{s(10), topH + s(14) + int32(i)*s(42), sideW - s(12), topH + s(14) + int32(i)*s(42) + s(34)}
		if i == sw.activeTab {
			drawCard(nr, tok.SurfaceCard, tok.AccentBlue)
			drawText(memDC, label, winRect{nr.Left + s(12), nr.Top, nr.Right, nr.Bottom}, tok.AccentBlue, dtLeft|dtVCenter|dtSingleLine)
		} else {
			drawText(memDC, label, winRect{nr.Left + s(12), nr.Top, nr.Right, nr.Bottom}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
		}
		idx := i
		sw.addHit(nr, func() {
			sw.activeTab = idx
			sw.focusedInput = ""
			sw.confirmDeleteSesID = ""
			sw.confirmDeleteSlug = ""
			sw.confirmDeleteKube = ""
		})
	}

	cx := sideW + s(24)
	cw := w - cx - s(24)
	cy := topH + s(18)

	switch sw.activeTab {
	case 0: // Tab 0: 会话 (Section 5.3)
		procSelectObject.Call(memDC, fontBold)
		drawText(memDC, "▤  会话", winRect{cx, cy, cx + s(200), cy + s(28)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
		procSelectObject.Call(memDC, fontReg)
		if !sw.sessionFormOpen {
			drawBorderedBtn(winRect{cx + cw - s(96), cy, cx + cw, cy + s(28)}, "+ 添加", tok.SurfaceCard, tok.AccentBlue, tok.AccentBlue, func() {
				sw.sessionFormOpen = true
				sw.sessionForm = config.SessionProfile{Namespace: "default", WorkDir: "~"}
				choices := sw.allContextChoices()
				if len(choices) > 0 {
					sw.sessionForm.ClusterSlug = choices[0].clusterSlug
					sw.sessionForm.Context = choices[0].contextName
					sw.sessionForm.Namespace = choices[0].defaultNS
				}
				sw.asyncMu.Lock()
				if len(sw.discoveredBins) > 0 {
					sw.sessionForm.Kubectl = sw.discoveredBins[0].Version
				}
				sw.asyncMu.Unlock()
				sw.focusedInput = "ses_name"
				sw.sessionStatusMsg = ""
			})
		}
		cy += s(36)
		fillSolid(memDC, winRect{cx, cy, cx + cw, cy + 1}, tok.BorderDefault)
		cy += s(14)

		if sw.sessionStatusMsg != "" {
			drawText(memDC, sw.sessionStatusMsg, winRect{cx, cy, cx + cw, cy + s(22)}, tok.AccentBlue, dtLeft|dtVCenter|dtSingleLine)
			cy += s(26)
		}

		if sw.sessionFormOpen {
			// Exact 5-field Add/Modify Session Form (Section 5.3)
			fTitle := "添加会话"
			if sw.sessionForm.ID != "" {
				fTitle = "修改会话"
			}
			procSelectObject.Call(memDC, fontBold)
			drawText(memDC, fTitle, winRect{cx, cy, cx + cw, cy + s(24)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
			procSelectObject.Call(memDC, fontReg)
			cy += s(32)

			// 1. 会话名称
			drawText(memDC, "会话名称 *", winRect{cx, cy, cx + s(95), cy + s(30)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
			drawInput(winRect{cx + s(100), cy, cx + cw, cy + s(30)}, "ses_name", sw.sessionForm.Name, "例如: Demo-PROD")
			cy += s(40)

			// 2. Context
			drawText(memDC, "Context *", winRect{cx, cy, cx + s(95), cy + s(30)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
			choices := sw.allContextChoices()
			if len(choices) == 0 {
				drawText(memDC, "暂无可用 Context，请先前往「Context」页面导入", winRect{cx + s(100), cy, cx + cw - s(115), cy + s(30)}, tok.ActionDanger, dtLeft|dtVCenter|dtSingleLine)
				drawBorderedBtn(winRect{cx + cw - s(108), cy, cx + cw, cy + s(30)}, "前往导入", tok.SurfaceCard, tok.AccentBlue, tok.AccentBlue, func() {
					sw.activeTab = 1
				})
			} else {
				ctxLbl := sw.sessionForm.Context
				for _, ch := range choices {
					if ch.clusterSlug == sw.sessionForm.ClusterSlug && ch.contextName == sw.sessionForm.Context {
						ctxLbl = fmt.Sprintf("%s  (%s)", ch.contextName, ch.clusterName)
						break
					}
				}
				drawBorderedBtn(winRect{cx + s(100), cy, cx + cw, cy + s(30)}, ctxLbl+"  ▾", tok.InputBg, tok.BorderDefault, tok.TextPrimary, func() {
					next := 0
					for i, ch := range choices {
						if ch.clusterSlug == sw.sessionForm.ClusterSlug && ch.contextName == sw.sessionForm.Context {
							next = (i + 1) % len(choices)
							break
						}
					}
					picked := choices[next]
					sw.sessionForm.ClusterSlug = picked.clusterSlug
					sw.sessionForm.Context = picked.contextName
					sw.sessionForm.Namespace = picked.defaultNS
				})
			}
			cy += s(40)

			// 3. Kubectl
			drawText(memDC, "Kubectl *", winRect{cx, cy, cx + s(95), cy + s(30)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
			sw.asyncMu.Lock()
			bins := append([]config.DiscoveredKubectl(nil), sw.discoveredBins...)
			sw.asyncMu.Unlock()
			if len(bins) == 0 {
				drawText(memDC, "暂无扫描到的 kubectl 版本，请先在「Kubectl」页配置或导入", winRect{cx + s(100), cy, cx + cw - s(115), cy + s(30)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
				drawBorderedBtn(winRect{cx + cw - s(108), cy, cx + cw, cy + s(30)}, "前往配置", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, func() {
					sw.activeTab = 2
				})
			} else {
				kLbl := sw.sessionForm.Kubectl
				if kLbl == "" {
					kLbl = bins[0].Version
					sw.sessionForm.Kubectl = kLbl
				}
				if !strings.HasPrefix(kLbl, "v") {
					kLbl = "v" + kLbl
				}
				drawBorderedBtn(winRect{cx + s(100), cy, cx + cw, cy + s(30)}, kLbl+"  ▾", tok.InputBg, tok.BorderDefault, tok.TextPrimary, func() {
					next := 0
					for i, b := range bins {
						if strings.EqualFold(b.Version, sw.sessionForm.Kubectl) {
							next = (i + 1) % len(bins)
							break
						}
					}
					sw.sessionForm.Kubectl = bins[next].Version
				})
			}
			cy += s(40)

			// 4. Namespace
			drawText(memDC, "Namespace", winRect{cx, cy, cx + s(95), cy + s(30)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
			drawInput(winRect{cx + s(100), cy, cx + cw, cy + s(30)}, "ses_ns", sw.sessionForm.Namespace, "default")
			cy += s(40)

			// 5. 工作目录 + 浏览...
			drawText(memDC, "工作目录", winRect{cx, cy, cx + s(95), cy + s(30)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
			drawInput(winRect{cx + s(100), cy, cx + cw - s(96), cy + s(30)}, "ses_wd", sw.sessionForm.WorkDir, "留空使用默认目录，支持 %USERPROFILE% 或 ~")
			drawBorderedBtn(winRect{cx + cw - s(88), cy, cx + cw, cy + s(30)}, "浏览...", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, func() {
				if dir, ok := selectFolderDialog(sw.hwnd, "选择会话工作目录"); ok && dir != "" {
					sw.sessionForm.WorkDir = dir
				}
			})
			cy += s(48)

			// Bottom Cancel / Save
			drawBorderedBtn(winRect{cx + cw - s(200), cy, cx + cw - s(106), cy + s(32)}, "取消", tok.SurfaceCard, tok.BorderDefault, tok.TextMuted, func() {
				sw.sessionFormOpen = false
				sw.focusedInput = ""
			})
			drawBorderedBtn(winRect{cx + cw - s(96), cy, cx + cw, cy + s(32)}, "保存", tok.AccentBlue, tok.AccentBlue, tok.TextInverse, func() {
				if strings.TrimSpace(sw.sessionForm.Namespace) == "" {
					sw.sessionForm.Namespace = "default"
				}
				updated, err := config.UpsertSession("", sw.sessionForm)
				if err != nil {
					sw.sessionStatusMsg = "保存失败: " + err.Error()
					return
				}
				sw.sessions = updated
				sw.sessionFormOpen = false
				sw.focusedInput = ""
				sw.sessionStatusMsg = ""
			})
		} else if len(sw.sessions) == 0 {
			drawText(memDC, "暂无会话，点击右上角「+ 添加」创建第一个 Kubernetes 会话", winRect{cx, cy + s(60), cx + cw, cy + s(90)}, tok.TextMuted, dtCenter|dtVCenter|dtSingleLine)
		} else {
			for i, ses := range sw.sessions {
				if i >= 7 {
					break
				}
				cardR := winRect{cx, cy, cx + cw, cy + s(58)}
				drawCard(cardR, tok.SurfaceCard, tok.BorderDefault)

				procSelectObject.Call(memDC, fontBold)
				drawText(memDC, "⎈  "+ses.Name, winRect{cardR.Left + s(12), cardR.Top + s(6), cardR.Right - s(245), cardR.Top + s(28)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
				procSelectObject.Call(memDC, fontReg)

				kv := ses.Kubectl
				if kv == "" {
					kv = "default"
				} else if !strings.HasPrefix(kv, "v") {
					kv = "v" + kv
				}
				wd := ses.WorkDir
				if wd == "" {
					wd = "~"
				}
				meta := fmt.Sprintf("◎ %s    ⌘ %s    ⌂ %s", truncateRunes(ses.Context, 18), kv, truncateRunes(wd, 28))
				drawText(memDC, meta, winRect{cardR.Left + s(14), cardR.Top + s(30), cardR.Right - s(245), cardR.Bottom - s(6)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)

				sesCopy := ses
				// OPEN / MODIFY / DELETE (matching v5.0 Section 5.3)
				drawBorderedBtn(winRect{cardR.Right - s(236), cardR.Top + s(14), cardR.Right - s(168), cardR.Bottom - s(14)}, "OPEN", tok.SurfaceSubtle, tok.ActionOk, tok.ActionOk, func() {
					_ = sw.app.newTabFromSession(sesCopy)
					sw.returnToMain()
				})
				drawBorderedBtn(winRect{cardR.Right - s(160), cardR.Top + s(14), cardR.Right - s(86), cardR.Bottom - s(14)}, "MODIFY", tok.SurfaceSubtle, tok.ActionModify, tok.ActionModify, func() {
					sw.sessionForm = sesCopy
					sw.sessionFormOpen = true
					sw.focusedInput = "ses_name"
					sw.confirmDeleteSesID = ""
				})
				delLbl := "DELETE"
				if sw.confirmDeleteSesID == ses.ID {
					delLbl = "确认删除?"
				}
				drawBorderedBtn(winRect{cardR.Right - s(78), cardR.Top + s(14), cardR.Right - s(8), cardR.Bottom - s(14)}, delLbl, tok.SurfaceSubtle, tok.ActionDanger, tok.ActionDanger, func() {
					if sw.confirmDeleteSesID != sesCopy.ID {
						sw.confirmDeleteSesID = sesCopy.ID
						sw.sessionStatusMsg = fmt.Sprintf("确认删除会话 \"%s\"？再次点击右侧按钮确认。", sesCopy.Name)
						return
					}
					if list, err := config.DeleteSession("", sesCopy.ID); err == nil {
						sw.sessions = list
						sw.sessionStatusMsg = ""
					}
					sw.confirmDeleteSesID = ""
				})
				cy += s(66)
			}
		}

	case 1: // Tab 1: Context (Section 5.4)
		procSelectObject.Call(memDC, fontBold)
		drawText(memDC, "◎  Context", winRect{cx, cy, cx + s(200), cy + s(28)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
		procSelectObject.Call(memDC, fontReg)

		drawBorderedBtn(winRect{cx + cw - s(278), cy, cx + cw - s(144), cy + s(28)}, "从文件导入...", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, func() {
			if p, ok := openFileDialog(sw.hwnd, "导入 kubeconfig (YAML / JSON)", []string{
				"Kubeconfig (*.yaml;*.yml;*.json;config)", "*.yaml;*.yml;*.json;config",
				"All Files (*.*)", "*.*",
			}); ok && p != "" {
				sw.importClusterFromFile(p)
			}
		})
		drawBorderedBtn(winRect{cx + cw - s(136), cy, cx + cw, cy + s(28)}, "从剪切板导入...", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, sw.importClusterFromClipboard)
		cy += s(36)
		fillSolid(memDC, winRect{cx, cy, cx + cw, cy + 1}, tok.BorderDefault)
		cy += s(14)

		if sw.clusterStatusMsg != "" {
			drawText(memDC, sw.clusterStatusMsg, winRect{cx, cy, cx + cw, cy + s(22)}, tok.AccentBlue, dtLeft|dtVCenter|dtSingleLine)
			cy += s(26)
		}

		if sw.renamingSlug != "" {
			drawText(memDC, "重命名:", winRect{cx, cy, cx + s(64), cy + s(28)}, tok.AccentBlue, dtLeft|dtVCenter|dtSingleLine)
			drawInput(winRect{cx + s(68), cy, cx + cw - s(152), cy + s(28)}, "clu_rename", sw.renameDraft, "输入新的 Context 显示名")
			drawBorderedBtn(winRect{cx + cw - s(144), cy, cx + cw - s(76), cy + s(28)}, "保存", tok.AccentBlue, tok.AccentBlue, tok.TextInverse, func() {
				if err := config.RenameCluster("", sw.renamingSlug, sw.renameDraft); err != nil {
					sw.clusterStatusMsg = "重命名失败: " + err.Error()
				} else {
					sw.clusters = config.LoadClustersV4("")
					sw.clusterStatusMsg = "✓ Context 显示名称已更新"
				}
				sw.renamingSlug = ""
				sw.focusedInput = ""
			})
			drawBorderedBtn(winRect{cx + cw - s(68), cy, cx + cw, cy + s(28)}, "取消", tok.SurfaceCard, tok.BorderDefault, tok.TextMuted, func() {
				sw.renamingSlug = ""
				sw.focusedInput = ""
			})
			cy += s(36)
		}

		if len(sw.clusters) == 0 {
			drawText(memDC, "暂无 Context，点击右上角「从文件导入...」或「从剪切板导入...」添加 kubeconfig", winRect{cx, cy + s(60), cx + cw, cy + s(90)}, tok.TextMuted, dtCenter|dtVCenter|dtSingleLine)
		} else {
			for i, cl := range sw.clusters {
				if i >= 7 {
					break
				}
				cardR := winRect{cx, cy, cx + cw, cy + s(58)}
				drawCard(cardR, tok.SurfaceCard, tok.BorderDefault)

				procSelectObject.Call(memDC, fontBold)
				drawText(memDC, "◎  "+cl.Name, winRect{cardR.Left + s(12), cardR.Top + s(6), cardR.Right - s(240), cardR.Top + s(28)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
				procSelectObject.Call(memDC, fontReg)

				clCopy := cl
				drawBorderedBtn(winRect{cardR.Right - s(232), cardR.Top + s(14), cardR.Right - s(174), cardR.Bottom - s(14)}, "改名", tok.SurfaceSubtle, tok.BorderDefault, tok.TextMuted, func() {
					sw.renamingSlug = clCopy.Slug
					sw.renameDraft = clCopy.Name
					sw.focusedInput = "clu_rename"
				})

				userLbl := cl.UserName
				if userLbl == "" {
					userLbl = "-"
				}
				meta := fmt.Sprintf("🌐 %s    👤 %s", truncateRunes(cl.Server, 36), truncateRunes(userLbl, 20))
				drawText(memDC, meta, winRect{cardR.Left + s(14), cardR.Top + s(30), cardR.Right - s(240), cardR.Bottom - s(6)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)

				// TEST button with 5s timeout & 1s OK / Error auto-reset (Section 5.4 & TC-05)
				sw.asyncMu.Lock()
				ts := sw.testStates[cl.Slug]
				sw.asyncMu.Unlock()
				testLbl := "TEST"
				testCol := tok.AccentBlue
				switch ts.label {
				case "...":
					testLbl = "..."
					testCol = tok.TextMuted
				case "OK":
					testLbl = "OK"
					testCol = tok.ActionOk
				case "Error":
					testLbl = "Error"
					testCol = tok.ActionDanger
				}
				drawBorderedBtn(winRect{cardR.Right - s(166), cardR.Top + s(14), cardR.Right - s(92), cardR.Bottom - s(14)}, testLbl, tok.SurfaceSubtle, testCol, testCol, func() {
					sw.asyncMu.Lock()
					if sw.testStates[clCopy.Slug].label == "..." {
						sw.asyncMu.Unlock()
						return
					}
					sw.testStates[clCopy.Slug] = testState{label: "..."}
					sw.asyncMu.Unlock()

					ctxName := ""
					if len(clCopy.Contexts) > 0 {
						ctxName = clCopy.Contexts[0]
					}
					kbin := config.ResolveKubectlExe(sw.app.cfg.AppDir, sw.draft, "")
					go func(slug, kexe, kc, ctxN string) {
						ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
						_, err := kube.TestConnection(ctx, kexe, kc, ctxN)
						cancel()

						sw.asyncMu.Lock()
						if err != nil {
							sw.testStates[slug] = testState{label: "Error", detail: err.Error()}
							sw.clusterStatusMsg = fmt.Sprintf("✗ %s 连接失败: %s", clCopy.Name, truncateRunes(err.Error(), 60))
						} else {
							sw.testStates[slug] = testState{label: "OK"}
							sw.clusterStatusMsg = fmt.Sprintf("✓ %s 连接测试成功", clCopy.Name)
						}
						sw.asyncMu.Unlock()
						if sw.hwnd != 0 {
							procPostMessageW.Call(sw.hwnd, wmAppSettingsTestResult, 0, 0)
						}
						// Auto-reset back to TEST after 1s (Section 5.4)
						time.Sleep(1 * time.Second)
						sw.asyncMu.Lock()
						delete(sw.testStates, slug)
						sw.asyncMu.Unlock()
						if sw.hwnd != 0 {
							procPostMessageW.Call(sw.hwnd, wmAppSettingsTestResult, 0, 0)
						}
					}(clCopy.Slug, kbin, clCopy.KubeconfigPath, ctxName)
				})

				delLbl := "DELETE"
				if sw.confirmDeleteSlug == cl.Slug {
					delLbl = "确认删除?"
				}
				drawBorderedBtn(winRect{cardR.Right - s(84), cardR.Top + s(14), cardR.Right - s(8), cardR.Bottom - s(14)}, delLbl, tok.SurfaceSubtle, tok.ActionDanger, tok.ActionDanger, func() {
					if sw.confirmDeleteSlug != clCopy.Slug {
						sw.confirmDeleteSlug = clCopy.Slug
						affected := config.CountSessionsForCluster("", clCopy.Slug)
						if affected > 0 {
							sw.clusterStatusMsg = fmt.Sprintf("⚠ 有 %d 个会话引用此 Context，再次点击「确认删除?」将移除", affected)
						} else {
							sw.clusterStatusMsg = fmt.Sprintf("再次点击「确认删除?」以删除 Context「%s」", clCopy.Name)
						}
						return
					}
					if err := config.DeleteStoredCluster("", clCopy.Slug); err == nil {
						sw.clusters = config.LoadClustersV4("")
						sw.clusterStatusMsg = ""
					}
					sw.confirmDeleteSlug = ""
				})
				cy += s(66)
			}
		}

	case 2: // Tab 2: Kubectl (Section 5.5)
		procSelectObject.Call(memDC, fontBold)
		drawText(memDC, "⌘  Kubectl", winRect{cx, cy, cx + s(180), cy + s(28)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
		procSelectObject.Call(memDC, fontReg)

		primaryAbs := config.ResolveProbeDir(sw.app.cfg.AppDir, sw.draft.KubectlDir)
		// 3 top buttons: 修改路径 / 重新扫描 / 导入EXE
		drawBorderedBtn(winRect{cx + cw - s(296), cy, cx + cw - s(204), cy + s(28)}, "修改路径", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, func() {
			if dir, ok := selectFolderDialog(sw.hwnd, "选择 kubectl 探测目录"); ok && dir != "" {
				sw.draft.KubectlDir = dir
				sw.applyAndPersistSettings()
				sw.rescanKubectlAsync()
			}
		})
		drawBorderedBtn(winRect{cx + cw - s(196), cy, cx + cw - s(104), cy + s(28)}, "重新扫描", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, sw.rescanKubectlAsync)
		drawBorderedBtn(winRect{cx + cw - s(96), cy, cx + cw, cy + s(28)}, "导入EXE", tok.SurfaceCard, tok.AccentBlue, tok.AccentBlue, func() {
			if p, ok := openFileDialog(sw.hwnd, "导入 kubectl.exe", []string{
				"kubectl Executable (*.exe)", "*.exe",
			}); ok && p != "" {
				imported, err := config.ImportKubectlBinaryStrict(sw.app.cfg.AppDir, sw.draft.KubectlDir, p)
				if err != nil {
					sw.kubectlStatus = err.Error()
				} else {
					sw.kubectlStatus = fmt.Sprintf("✓ 已导入 v%s (sha256: %s)", imported.Version, truncateRunes(imported.SHA256, 16))
					sw.rescanKubectlAsync()
				}
			}
		})
		cy += s(36)
		fillSolid(memDC, winRect{cx, cy, cx + cw, cy + 1}, tok.BorderDefault)
		cy += s(10)

		// Clickable Current Path bar (opens Explorer without extra toolbar buttons — Delta #3)
		pathR := winRect{cx, cy, cx + cw, cy + s(24)}
		drawText(memDC, "Current Path: "+primaryAbs+"  (点击打开目录)", pathR, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
		sw.addHit(pathR, func() { _ = openFolderInExplorer(primaryAbs) })
		cy += s(28)

		sw.asyncMu.Lock()
		kStatus := sw.kubectlStatus
		bins := append([]config.DiscoveredKubectl(nil), sw.discoveredBins...)
		sw.asyncMu.Unlock()
		if kStatus != "" {
			drawText(memDC, kStatus, winRect{cx, cy, cx + cw, cy + s(22)}, tok.AccentBlue, dtLeft|dtVCenter|dtSingleLine)
			cy += s(26)
		}

		if len(bins) == 0 {
			drawText(memDC, "未识别到 kubectl.exe，请放入 Current Path 后点击「重新扫描」或点击「导入EXE」", winRect{cx, cy + s(50), cx + cw, cy + s(80)}, tok.TextMuted, dtCenter|dtVCenter|dtSingleLine)
		} else {
			for i, b := range bins {
				if i >= 6 {
					break
				}
				cardR := winRect{cx, cy, cx + cw, cy + s(58)}
				drawCard(cardR, tok.SurfaceCard, tok.BorderDefault)

				srcBadge := "目录"
				if b.Source == config.KubectlSourcePath {
					srcBadge = "PATH"
				}
				verTitle := b.Version
				if !strings.HasPrefix(verTitle, "v") {
					verTitle = "v" + verTitle
				}
				isDef := strings.EqualFold(strings.TrimPrefix(sw.draft.DefaultKubectl, "v"), strings.TrimPrefix(b.Version, "v"))
				defBadge := ""
				if isDef {
					defBadge = "  [默认]"
				}

				procSelectObject.Call(memDC, fontBold)
				drawText(memDC, fmt.Sprintf("⌘  %s  (%s)%s", verTitle, srcBadge, defBadge), winRect{cardR.Left + s(12), cardR.Top + s(6), cardR.Right - s(165), cardR.Top + s(28)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
				procSelectObject.Call(memDC, fontMono)
				shaLine := "sha256: " + b.SHA256
				drawText(memDC, truncateRunes(shaLine, 72), winRect{cardR.Left + s(14), cardR.Top + s(32), cardR.Right - s(100), cardR.Bottom - s(6)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
				procSelectObject.Call(memDC, fontReg)

				bCopy := b
				if !isDef {
					drawBorderedBtn(winRect{cardR.Right - s(158), cardR.Top + s(14), cardR.Right - s(92), cardR.Bottom - s(14)}, "设为默认", tok.SurfaceSubtle, tok.BorderDefault, tok.TextMuted, func() {
						sw.draft.DefaultKubectl = bCopy.Version
						sw.applyAndPersistSettings()
					})
				}

				if b.Source == config.KubectlSourcePath {
					drawBorderedBtn(winRect{cardR.Right - s(84), cardR.Top + s(14), cardR.Right - s(8), cardR.Bottom - s(14)}, "系统PATH", tok.SurfaceSubtle, tok.BorderDefault, tok.TextMuted, func() {
						sw.kubectlStatus = "系统 PATH 中的 kubectl.exe 不可直接删除"
					})
				} else {
					delLbl := "DELETE"
					if sw.confirmDeleteKube == b.ExePath {
						delLbl = "确认删除?"
					}
					drawBorderedBtn(winRect{cardR.Right - s(84), cardR.Top + s(14), cardR.Right - s(8), cardR.Bottom - s(14)}, delLbl, tok.SurfaceSubtle, tok.ActionDanger, tok.ActionDanger, func() {
						if sw.confirmDeleteKube != bCopy.ExePath {
							sw.confirmDeleteKube = bCopy.ExePath
							sw.kubectlStatus = fmt.Sprintf("再次点击「确认删除?」删除 %s", bCopy.ExePath)
							return
						}
						if err := config.DeleteManagedKubectl(primaryAbs, bCopy.ExePath); err != nil {
							sw.kubectlStatus = "删除失败: " + err.Error()
						} else {
							sw.kubectlStatus = "✓ 已删除 " + bCopy.Version
							sw.rescanKubectlAsync()
						}
						sw.confirmDeleteKube = ""
					})
				}
				cy += s(66)
			}
		}

	case 3: // Tab 3: 外观与通用 (Section 5.6 — Left sub-nav: 外观 | 通用设置)
		procSelectObject.Call(memDC, fontBold)
		drawText(memDC, "◐  外观与通用", winRect{cx, cy, cx + cw, cy + s(28)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
		procSelectObject.Call(memDC, fontReg)
		cy += s(36)
		fillSolid(memDC, winRect{cx, cy, cx + cw, cy + 1}, tok.BorderDefault)
		cy += s(14)

		subW := s(126)
		subItems := []string{"外观", "通用设置"}
		for i, lbl := range subItems {
			sr := winRect{cx, cy + int32(i)*s(38), cx + subW - s(10), cy + int32(i)*s(38) + s(32)}
			if i == sw.appearanceSub {
				drawCard(sr, tok.SurfaceCard, tok.AccentBlue)
				drawText(memDC, lbl, sr, tok.AccentBlue, dtCenter|dtVCenter|dtSingleLine)
			} else {
				drawText(memDC, lbl, sr, tok.TextMuted, dtCenter|dtVCenter|dtSingleLine)
			}
			idx := i
			sw.addHit(sr, func() { sw.appearanceSub = idx })
		}
		fillSolid(memDC, winRect{cx + subW, cy, cx + subW + 1, h - s(20)}, tok.BorderDefault)

		rx := cx + subW + s(18)
		rw := cw - subW - s(18)
		ry := cy

		if sw.appearanceSub == 0 {
			// Sub-page 1: 外观 (配色方案 + Live View + 字体和字号双卡片)
			topCard := winRect{rx, ry, rx + rw, ry + s(224)}
			drawCard(topCard, tok.SurfaceCard, tok.BorderDefault)
			drawText(memDC, "🎨  配色方案", winRect{rx + s(14), ry + s(8), rx + rw - s(14), ry + s(32)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
			fillSolid(memDC, winRect{rx + 1, ry + s(36), rx + rw - 1, ry + s(37)}, tok.BorderDefault)

			themes := config.AllThemes("")
			drawText(memDC, "方案:", winRect{rx + s(14), ry + s(46), rx + s(64), ry + s(74)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
			drawBorderedBtn(winRect{rx + s(68), ry + s(46), rx + s(260), ry + s(74)}, sw.draft.Theme+"  ▾", tok.InputBg, tok.BorderDefault, tok.TextPrimary, func() {
				next := 0
				for i, t := range themes {
					if t.Name == sw.draft.Theme {
						next = (i + 1) % len(themes)
						break
					}
				}
				sw.draft.Theme = themes[next].Name
				sw.applyAndPersistSettings()
			})

			// Live View Preview Card (Section 5.6(1))
			activeTheme := config.FindTheme(sw.draft.Theme, "")
			lvR := winRect{rx + s(14), ry + s(84), rx + rw - s(14), ry + s(210)}
			drawCard(lvR, rgbaToRef(activeTheme.Background), tok.BorderDefault)
			procSelectObject.Call(memDC, fontMono)
			drawText(memDC, "Live View", winRect{lvR.Right - s(88), lvR.Top + s(6), lvR.Right - s(10), lvR.Top + s(24)}, tok.TextMuted, dtRight|dtVCenter|dtSingleLine)
			fgRef := rgbaToRef(activeTheme.Foreground)
			okRef := rgbRef(activeTheme.ANSI16[2][0], activeTheme.ANSI16[2][1], activeTheme.ANSI16[2][2])
			drawText(memDC, "~ -> $ kubectl get nodes -A", winRect{lvR.Left + s(12), lvR.Top + s(10), lvR.Right - s(92), lvR.Top + s(32)}, rgbaToRef(activeTheme.Accent), dtLeft|dtVCenter|dtSingleLine)
			drawText(memDC, "NAMESPACE  NAME      READY  STATUS   RESTARTS  AGE", winRect{lvR.Left + s(12), lvR.Top + s(36), lvR.Right - s(12), lvR.Top + s(58)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
			drawText(memDC, "ns1        pod-aaaa  1/1    Running  0         13d", winRect{lvR.Left + s(12), lvR.Top + s(62), lvR.Right - s(12), lvR.Top + s(84)}, okRef, dtLeft|dtVCenter|dtSingleLine)
			drawText(memDC, "ns2        pod-bbb   1/1    Running  0         364d", winRect{lvR.Left + s(12), lvR.Top + s(88), lvR.Right - s(12), lvR.Top + s(110)}, fgRef, dtLeft|dtVCenter|dtSingleLine)
			procSelectObject.Call(memDC, fontReg)

			ry += s(240)

			// Bottom Card: 字体和字号 (two side-by-side equal cards)
			botCard := winRect{rx, ry, rx + rw, ry + s(172)}
			drawCard(botCard, tok.SurfaceCard, tok.BorderDefault)
			drawText(memDC, "Aa  字体和字号", winRect{rx + s(14), ry + s(8), rx + rw - s(14), ry + s(32)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
			fillSolid(memDC, winRect{rx + 1, ry + s(36), rx + rw - 1, ry + s(37)}, tok.BorderDefault)

			halfW := (rw - s(42)) / 2
			leftMini := winRect{rx + s(14), ry + s(48), rx + s(14) + halfW, ry + s(156)}
			rightMini := winRect{rx + s(28) + halfW, ry + s(48), rx + rw - s(14), ry + s(156)}
			drawCard(leftMini, tok.InputBg, tok.BorderDefault)
			drawCard(rightMini, tok.InputBg, tok.BorderDefault)

			// Left Mini-card: 字体
			fontList := []string{"Consolas", "JetBrains Mono", "Noto Sans Mono CJK SC", "Cascadia Mono"}
			drawBorderedBtn(winRect{leftMini.Right - s(54), leftMini.Top + s(8), leftMini.Right - s(8), leftMini.Top + s(30)}, "切换", tok.SurfaceCard, tok.BorderDefault, tok.ActionModify, func() {
				next := 0
				for i, f := range fontList {
					if strings.EqualFold(f, sw.draft.FontFamily) {
						next = (i + 1) % len(fontList)
						break
					}
				}
				sw.draft.FontFamily = fontList[next]
				sw.applyAndPersistSettings()
			})
			procSelectObject.Call(memDC, fontLarge)
			drawText(memDC, sw.draft.FontFamily, winRect{leftMini.Left + s(8), leftMini.Top + s(24), leftMini.Right - s(8), leftMini.Bottom - s(24)}, tok.TextPrimary, dtCenter|dtVCenter|dtSingleLine)
			procSelectObject.Call(memDC, fontReg)
			drawText(memDC, "字体", winRect{leftMini.Left + s(12), leftMini.Bottom - s(26), leftMini.Left + s(80), leftMini.Bottom - s(6)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)

			// Right Mini-card: 字号
			drawBorderedBtn(winRect{rightMini.Right - s(66), rightMini.Top + s(8), rightMini.Right - s(39), rightMini.Top + s(30)}, "-", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, func() {
				if sw.draft.FontSize > 9.0 {
					sw.draft.FontSize -= 0.5
					sw.applyAndPersistSettings()
				}
			})
			drawBorderedBtn(winRect{rightMini.Right - s(35), rightMini.Top + s(8), rightMini.Right - s(8), rightMini.Top + s(30)}, "+", tok.SurfaceCard, tok.BorderDefault, tok.TextPrimary, func() {
				if sw.draft.FontSize < 28.0 {
					sw.draft.FontSize += 0.5
					sw.applyAndPersistSettings()
				}
			})
			procSelectObject.Call(memDC, fontLarge)
			drawText(memDC, fmt.Sprintf("%.1fpx", sw.draft.FontSize), winRect{rightMini.Left + s(8), rightMini.Top + s(24), rightMini.Right - s(8), rightMini.Bottom - s(24)}, tok.TextPrimary, dtCenter|dtVCenter|dtSingleLine)
			procSelectObject.Call(memDC, fontReg)
			drawText(memDC, "字号", winRect{rightMini.Left + s(12), rightMini.Bottom - s(26), rightMini.Left + s(80), rightMini.Bottom - s(6)}, tok.TextMuted, dtLeft|dtVCenter|dtSingleLine)
		} else {
			// Sub-page 2: 通用设置 — Exact 5 rectangular switch cards (Section 5.6(2) & Delta #6)
			drawText(memDC, "⚙  通用设置", winRect{rx, ry, rx + rw, ry + s(26)}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)
			ry += s(32)
			fillSolid(memDC, winRect{rx, ry, rx + rw, ry + 1}, tok.BorderDefault)
			ry += s(14)

			drawSwitchCard := func(label string, enabled bool, toggle func()) {
				cardR := winRect{rx, ry, rx + rw, ry + s(48)}
				drawCard(cardR, tok.SurfaceCard, tok.BorderDefault)
				drawText(memDC, label, winRect{cardR.Left + s(16), cardR.Top, cardR.Right - s(92), cardR.Bottom}, tok.TextPrimary, dtLeft|dtVCenter|dtSingleLine)

				swR := winRect{cardR.Right - s(76), cardR.Top + s(11), cardR.Right - s(14), cardR.Bottom - s(11)}
				if enabled {
					drawBorderedBtn(swR, "● ON", tok.ActionOk, tok.ActionOk, tok.TextInverse, toggle)
				} else {
					drawBorderedBtn(swR, "○ OFF", tok.InputBg, tok.BorderDefault, tok.TextMuted, toggle)
				}
				ry += s(56)
			}

			drawSwitchCard("启用Gamma字形锐化混合(1.45)", sw.draft.GammaBlend, func() {
				sw.draft.GammaBlend = !sw.draft.GammaBlend
				sw.applyAndPersistSettings()
			})
			drawSwitchCard("启用K8S状态关键字语义高亮", sw.draft.HighlightEnabled, func() {
				sw.draft.HighlightEnabled = !sw.draft.HighlightEnabled
				sw.applyAndPersistSettings()
			})
			drawSwitchCard("启用光标闪烁", sw.draft.CursorBlink, func() {
				sw.draft.CursorBlink = !sw.draft.CursorBlink
				sw.applyAndPersistSettings()
			})
			drawSwitchCard("选中文本自动复制(Copy on Select)", sw.draft.CopyOnSelect, func() {
				sw.draft.CopyOnSelect = !sw.draft.CopyOnSelect
				sw.applyAndPersistSettings()
			})
			drawSwitchCard("多行粘贴二次确认", sw.draft.MultilinePasteConfirm, func() {
				sw.draft.MultilinePasteConfirm = !sw.draft.MultilinePasteConfirm
				sw.applyAndPersistSettings()
			})
		}
	}

	procBitBlt.Call(hdc, 0, 0, uintptr(w), uintptr(h), memDC, 0, 0, srccopy)
}

func rgbRef(r, g, b uint8) uint32 {
	return uint32(r) | (uint32(g) << 8) | (uint32(b) << 16)
}

func rgbaToRef(c [4]float32) uint32 {
	clamp := func(v float32) uint8 {
		if v < 0 {
			return 0
		}
		if v > 1 {
			return 255
		}
		return uint8(v * 255)
	}
	return rgbRef(clamp(c[0]), clamp(c[1]), clamp(c[2]))
}

func fillSolid(hdc uintptr, r winRect, colorRef uint32) {
	brush, _, _ := procCreateSolidBrush.Call(uintptr(colorRef))
	if brush == 0 {
		return
	}
	procFillRect.Call(hdc, uintptr(unsafe.Pointer(&r)), brush)
	procDeleteObject.Call(brush)
}

func drawText(hdc uintptr, text string, r winRect, colorRef uint32, flags uint32) {
	procSetTextColor.Call(hdc, uintptr(colorRef))
	u16, _ := windows.UTF16FromString(text)
	if len(u16) == 0 {
		return
	}
	procDrawTextW.Call(hdc, uintptr(unsafe.Pointer(&u16[0])), uintptr(len(u16)-1), uintptr(unsafe.Pointer(&r)), uintptr(flags))
}
