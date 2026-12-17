//go:build windows

package ui

import (
	"context"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"

	"kubeterm/internal/completion"
	"kubeterm/internal/config"
	"kubeterm/internal/highlight"
	"kubeterm/internal/kube"
	"kubeterm/internal/logs"
	"kubeterm/internal/pty"
	"kubeterm/internal/terminal"
)

const (
	wmDestroy             = 0x0002
	wmSize                = 0x0005
	wmPaint               = 0x000F
	wmClose               = 0x0010
	wmEraseBkgnd          = 0x0014
	wmKeyDown             = 0x0100
	wmChar                = 0x0102
	wmSysKeyDown          = 0x0104
	wmSysChar             = 0x0106
	wmIMEStartComposition = 0x010D
	wmIMEComposition      = 0x010F
	wmTimer               = 0x0113
	wmMouseMove           = 0x0200
	wmLButtonDown         = 0x0201
	wmLButtonUp           = 0x0202
	wmRButtonUp           = 0x0205
	wmSetFocus            = 0x0007
	wmKillFocus           = 0x0008
	wmLButtonDblClk       = 0x0203
	wmMouseWheel          = 0x020A
	wmDPIChanged          = 0x02E0
	wmAppDirty            = 0x8001
	wmAppCompletionReady  = 0x8002
	wmAppKubeStatusReady  = 0x8003
	wmAppTitleChanged     = 0x8004
	wmAppTabExited        = 0x8005
	wmAppNsListReady      = 0x8006
	csDblClks             = 0x0008
	vkOemComma            = 0xBC

	sizeMinimized = 1

	wsOverlappedWindow = 0x00CF0000
	wsVisible          = 0x10000000
	cwUseDefault       = 0x80000000
	swShow             = 5
	swpNoZOrder        = 0x0004
	swpNoActivate      = 0x0010

	vkShift   = 0x10
	vkControl = 0x11
	vkMenu    = 0x12 // Alt

	idcIBeam = 32513

	frameTimerID          = 1
	frameIntervalMs       = 16 // ~60 FPS cap
	kubePollTimerID       = 2
	kubePollIntervalMs    = 2000
	resizeDebounceTimerID = 3
	resizeDebounceMs      = 30 // FR-P0-01: 25-30ms resize debounce
	cursorBlinkTimerID    = 4
	cursorBlinkMs         = 530

	dpiAwarenessPerMonitorV2 = ^uintptr(3)
)

var (
	user32DLL                     = windows.NewLazySystemDLL("user32.dll")
	kernel32Win                   = windows.NewLazySystemDLL("kernel32.dll")
	procRegisterClassExW          = user32DLL.NewProc("RegisterClassExW")
	procCreateWindowExW           = user32DLL.NewProc("CreateWindowExW")
	procDefWindowProcW            = user32DLL.NewProc("DefWindowProcW")
	procShowWindow                = user32DLL.NewProc("ShowWindow")
	procUpdateWindow              = user32DLL.NewProc("UpdateWindow")
	procGetMessageW               = user32DLL.NewProc("GetMessageW")
	procTranslateMessage          = user32DLL.NewProc("TranslateMessage")
	procDispatchMessageW          = user32DLL.NewProc("DispatchMessageW")
	procPostQuitMessage           = user32DLL.NewProc("PostQuitMessage")
	procPostMessageW              = user32DLL.NewProc("PostMessageW")
	procSetTimer                  = user32DLL.NewProc("SetTimer")
	procKillTimer                 = user32DLL.NewProc("KillTimer")
	procGetClientRect             = user32DLL.NewProc("GetClientRect")
	procGetKeyState               = user32DLL.NewProc("GetKeyState")
	procLoadCursorW               = user32DLL.NewProc("LoadCursorW")
	procSetWindowTextW            = user32DLL.NewProc("SetWindowTextW")
	procSetWindowPos              = user32DLL.NewProc("SetWindowPos")
	procSetCapture                = user32DLL.NewProc("SetCapture")
	procReleaseCapture            = user32DLL.NewProc("ReleaseCapture")
	procValidateRect              = user32DLL.NewProc("ValidateRect")
	procGetDpiForWindow           = user32DLL.NewProc("GetDpiForWindow")
	procSetProcessDpiAwarenessCtx = user32DLL.NewProc("SetProcessDpiAwarenessContext")
	procGetModuleHandleW          = kernel32Win.NewProc("GetModuleHandleW")
)

type wndClassExW struct {
	CbSize        uint32
	Style         uint32
	LpfnWndProc   uintptr
	CbClsExtra    int32
	CbWndExtra    int32
	HInstance     uintptr
	HIcon         uintptr
	HCursor       uintptr
	HbrBackground uintptr
	LpszMenuName  *uint16
	LpszClassName *uint16
	HIconSm       uintptr
}

type winMsg struct {
	HWnd    uintptr
	Message uint32
	WParam  uintptr
	LParam  uintptr
	Time    uint32
	Pt      winPoint
}

// AppConfig defines runtime paths and initial layout parameters for the KubeTerm GUI.
type AppConfig struct {
	AppDir          string
	BusyBoxPath     string
	ConPTYDir       string
	InitScriptPath  string
	KubectlPath     string
	ScrollbackLimit int
	InitialWidth    int32
	InitialHeight   int32
	Settings        config.Settings
}

type logTabState struct {
	active        bool
	target        string
	containers    []string
	containerIdx  int
	previous      bool
	paused        bool
	streamer      *logs.Streamer
	promptVisible bool
	promptInput   string
}

type tabSession struct {
	id             int
	title          string
	sessionName    string
	pty            *pty.ConPTYSession
	emu            *terminal.Emulator
	kubeConfig     string
	workDir          string
	startupCommand   string
	kubectlVersion   string
	clusterContext   string
	clusterNamespace string
	clusterServer    string

	exited   bool
	exitCode int

	logState logTabState
}

type completionOverlay struct {
	visible    bool
	query      completion.Query
	candidates []completion.Candidate
	selected   int
}

type searchOverlay struct {
	visible       bool
	query         string
	caseSensitive bool
	useRegex      bool
	matches       []terminal.SearchMatch
	activeIdx     int
	errMsg        string
}

type pasteConfirmOverlay struct {
	visible  bool
	text     string
	lines    int
	preview1 string
	preview2 string
}

type prodConfirmOverlay struct {
	visible bool
	command string
}

type appState struct {
	cfg      AppConfig
	hwnd     uintptr
	renderer Renderer
	atlas    *GlyphAtlas
	hlEngine *highlight.Engine
	compProv *completion.Provider

	width     uint32
	height    uint32
	dpi       float32
	minimized bool

	tabs      []*tabSession
	activeTab int
	nextTabID int

	dragging   bool
	dragStartR int
	dragStartC int

	dirty atomic.Bool

	compMu      sync.Mutex
	pendingComp *completionOverlay
	comp        completionOverlay

	search       searchOverlay
	pasteConfirm pasteConfirmOverlay
	prodConfirm  prodConfirmOverlay

	theme        config.Theme
	focused      bool
	cursorBlinkOn bool

	nsPopupVisible      bool
	nsPopupItems        []string
	sessionPopupVisible bool
	sessionPopupItems   []config.SessionProfile
	nsMu           sync.Mutex
	pendingNS      []string

	splitActive    bool
	splitRatio     float32
	splitDragging  bool
	splitHover     bool

	toastMsg   string
	toastUntil time.Time

	kubeMu     sync.RWMutex
	kubeStatus kube.Status
}

var activeApp *appState

// RunApp creates the native Win32 window, initializes D3D11 + ConPTY tabs, and runs the message loop.
func RunApp(cfg AppConfig, renderer Renderer, atlas *GlyphAtlas, hl *highlight.Engine, compProv *completion.Provider) error {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()

	if procSetProcessDpiAwarenessCtx.Find() == nil {
		_, _, _ = procSetProcessDpiAwarenessCtx.Call(dpiAwarenessPerMonitorV2)
	}

	if cfg.InitialWidth <= 0 {
		cfg.InitialWidth = 1180
	}
	if cfg.InitialHeight <= 0 {
		cfg.InitialHeight = 760
	}
	if cfg.ScrollbackLimit <= 0 {
		cfg.ScrollbackLimit = terminal.DefaultScrollbackLimit
	}
	if cfg.Settings.MultilinePasteThreshold <= 0 {
		cfg.Settings = config.DefaultSettings()
	}

	app := &appState{
		cfg:           cfg,
		renderer:      renderer,
		atlas:         atlas,
		hlEngine:      hl,
		compProv:      compProv,
		dpi:           96.0,
		theme:         config.FindTheme(cfg.Settings.Theme, ""),
		focused:       true,
		cursorBlinkOn: true,
		splitRatio:    0.5,
		kubeStatus: kube.Status{
			CurrentContext: "none",
			Namespace:      "default",
		},
	}
	terminal.SetANSI16Palette(app.theme.ANSI16)
	activeApp = app

	hInst, _, _ := procGetModuleHandleW.Call(0)
	className, _ := windows.UTF16PtrFromString("KubeTermMainWindow")
	windowTitle, _ := windows.UTF16PtrFromString("KubeTerm")
	hCursor, _, _ := procLoadCursorW.Call(0, idcIBeam)

	wc := wndClassExW{
		CbSize:        uint32(unsafe.Sizeof(wndClassExW{})),
		Style:         csDblClks,
		LpfnWndProc:   syscall.NewCallback(wndProc),
		HInstance:     hInst,
		HCursor:       hCursor,
		LpszClassName: className,
	}
	if r, _, err := procRegisterClassExW.Call(uintptr(unsafe.Pointer(&wc))); r == 0 {
		return fmt.Errorf("RegisterClassExW failed: %w", err)
	}

	hwnd, _, err := procCreateWindowExW.Call(
		0,
		uintptr(unsafe.Pointer(className)),
		uintptr(unsafe.Pointer(windowTitle)),
		wsOverlappedWindow|wsVisible,
		cwUseDefault, cwUseDefault,
		uintptr(cfg.InitialWidth), uintptr(cfg.InitialHeight),
		0, 0, hInst, 0,
	)
	if hwnd == 0 {
		return fmt.Errorf("CreateWindowExW failed: %w", err)
	}
	app.hwnd = hwnd

	if procGetDpiForWindow.Find() == nil {
		if d, _, _ := procGetDpiForWindow.Call(hwnd); d > 0 {
			app.dpi = float32(d)
		}
	}

	var rc winRect
	procGetClientRect.Call(hwnd, uintptr(unsafe.Pointer(&rc)))
	app.width = uint32(maxInt32(rc.Right-rc.Left, 1))
	app.height = uint32(maxInt32(rc.Bottom-rc.Top, 1))

	app.renderer.SetGammaBlend(cfg.Settings.GammaBlend)
	_ = app.atlas.UpdateTypography(cfg.Settings.FontPath, cfg.Settings.FontSize, cfg.Settings.LineHeight, app.dpi)
	if err := app.renderer.Init(hwnd, app.width, app.height, app.dpi); err != nil {
		return fmt.Errorf("D3D11 renderer init failed: %w", err)
	}
	defer app.renderer.Close()

	app.refreshKubeStatusSync()

	if err := app.newTab(); err != nil {
		return fmt.Errorf("failed to start initial ConPTY tab: %w", err)
	}
	defer app.closeAllTabs()

	procSetTimer.Call(hwnd, frameTimerID, frameIntervalMs, 0)
	procSetTimer.Call(hwnd, kubePollTimerID, kubePollIntervalMs, 0)
	procSetTimer.Call(hwnd, cursorBlinkTimerID, cursorBlinkMs, 0)
	defer procKillTimer.Call(hwnd, frameTimerID)
	defer procKillTimer.Call(hwnd, kubePollTimerID)
	defer procKillTimer.Call(hwnd, resizeDebounceTimerID)
	defer procKillTimer.Call(hwnd, cursorBlinkTimerID)

	procShowWindow.Call(hwnd, swShow)
	procUpdateWindow.Call(hwnd)
	app.dirty.Store(true)
	app.renderNow()

	var msg winMsg
	for {
		ret, _, _ := procGetMessageW.Call(uintptr(unsafe.Pointer(&msg)), 0, 0, 0)
		if int32(ret) <= 0 {
			break
		}
		procTranslateMessage.Call(uintptr(unsafe.Pointer(&msg)))
		procDispatchMessageW.Call(uintptr(unsafe.Pointer(&msg)))
	}
	return nil
}

func wndProc(hwnd uintptr, msg uint32, wParam, lParam uintptr) uintptr {
	app := activeApp
	if app == nil {
		r, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
		return r
	}

	switch msg {
	case wmEraseBkgnd:
		return 1

	case wmPaint:
		procValidateRect.Call(hwnd, 0)
		app.dirty.Store(true)
		app.renderNow()
		return 0

	case wmTimer:
		switch wParam {
		case frameTimerID:
			if !app.minimized && app.dirty.Swap(false) {
				app.renderNow()
			}
		case kubePollTimerID:
			app.refreshKubeStatusAsync()
		case resizeDebounceTimerID:
			procKillTimer.Call(hwnd, resizeDebounceTimerID)
			app.resizeAllTabs()
			app.dirty.Store(true)
		case cursorBlinkTimerID:
			if app.cfg.Settings.CursorBlink && app.focused && !app.minimized {
				app.cursorBlinkOn = !app.cursorBlinkOn
				app.dirty.Store(true)
			}
		}
		return 0

	case wmAppDirty:
		app.dirty.Store(true)
		return 0

	case wmAppCompletionReady:
		app.compMu.Lock()
		if app.pendingComp != nil {
			app.comp = *app.pendingComp
			app.pendingComp = nil
		}
		app.compMu.Unlock()
		app.dirty.Store(true)
		return 0

	case wmAppKubeStatusReady:
		app.dirty.Store(true)
		return 0

	case wmAppTitleChanged:
		app.syncWindowTitle()
		app.dirty.Store(true)
		return 0

	case wmAppTabExited:
		app.dirty.Store(true)
		return 0

	case wmAppNsListReady:
		app.nsMu.Lock()
		app.nsPopupItems = append([]string(nil), app.pendingNS...)
		app.nsMu.Unlock()
		if len(app.nsPopupItems) > 0 {
			app.nsPopupVisible = true
		}
		app.dirty.Store(true)
		return 0

	case wmSetFocus:
		app.focused = true
		app.cursorBlinkOn = true
		app.dirty.Store(true)
		return 0

	case wmKillFocus:
		app.focused = false
		app.dirty.Store(true)
		return 0

	case wmLButtonDblClk:
		x := int32(int16(lParam & 0xFFFF))
		app.handleLButtonDblClk(x)
		return 0

	case wmSize:
		if wParam == sizeMinimized {
			app.minimized = true
			app.renderer.TrimMemory()
			return 0
		}
		app.minimized = false
		w := uint32(lParam & 0xFFFF)
		h := uint32((lParam >> 16) & 0xFFFF)
		if w > 0 && h > 0 && (w != app.width || h != app.height) {
			app.width = w
			app.height = h
			_ = app.renderer.Resize(w, h, app.dpi)
			// Schedule debounced PTY resize (30ms)
			procSetTimer.Call(hwnd, resizeDebounceTimerID, resizeDebounceMs, 0)
			app.dirty.Store(true)
		}
		return 0

	case wmDPIChanged:
		// FR-P0-02: Apply suggested window rect across monitors with different DPI scaling
		newDPI := float32(wParam & 0xFFFF)
		if newDPI > 0 {
			app.dpi = newDPI
			if lParam != 0 {
				suggested := (*winRect)(unsafe.Pointer(lParam))
				procSetWindowPos.Call(
					hwnd, 0,
					uintptr(suggested.Left), uintptr(suggested.Top),
					uintptr(suggested.Right-suggested.Left), uintptr(suggested.Bottom-suggested.Top),
					swpNoZOrder|swpNoActivate,
				)
			}
			_ = app.renderer.Resize(app.width, app.height, app.dpi)
			procSetTimer.Call(hwnd, resizeDebounceTimerID, resizeDebounceMs, 0)
			app.dirty.Store(true)
		}
		return 0

	case wmIMEStartComposition, wmIMEComposition:
		app.updateIMEAnchor()
		r, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
		return r

	case wmKeyDown, wmSysKeyDown:
		if app.handleKeyDown(uint32(wParam)) {
			return 0
		}
		r, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
		return r

	case wmChar, wmSysChar:
		app.handleChar(rune(wParam))
		return 0

	case wmLButtonDown:
		x := int32(int16(lParam & 0xFFFF))
		y := int32(int16((lParam >> 16) & 0xFFFF))
		app.handleLButtonDown(x, y)
		return 0

	case wmMouseMove:
		x := int32(int16(lParam & 0xFFFF))
		y := int32(int16((lParam >> 16) & 0xFFFF))
		if app.splitDragging && app.width > 0 {
			r := float32(x) / float32(app.width)
			if r < 0.2 {
				r = 0.2
			}
			if r > 0.8 {
				r = 0.8
			}
			app.splitRatio = r
			app.dirty.Store(true)
			return 0
		}
		if app.splitActive {
			divX := float32(app.width) * app.splitRatio
			hov := float32(x) >= divX-5 && float32(x) <= divX+5
			if hov != app.splitHover {
				app.splitHover = hov
				app.dirty.Store(true)
			}
		}
		if app.dragging {
			app.handleMouseDrag(x, y)
		}
		return 0

	case wmLButtonUp:
		if app.splitDragging {
			app.splitDragging = false
			procReleaseCapture.Call()
			return 0
		}
		if app.dragging {
			app.dragging = false
			procReleaseCapture.Call()
			if app.cfg.Settings.CopyOnSelect {
				if tab := app.currentTab(); tab != nil && tab.emu.HasSelection() {
					_ = setClipboardText(app.hwnd, tab.emu.SelectedText())
					app.showToast("已自动复制选中文本")
				}
			}
		}
		return 0

	case wmRButtonUp:
		app.requestPasteClipboard()
		return 0

	case wmMouseWheel:
		delta := int16((wParam >> 16) & 0xFFFF)
		if tab := app.currentTab(); tab != nil {
			lines := int(delta) / 40
			if lines == 0 {
				if delta > 0 {
					lines = 3
				} else {
					lines = -3
				}
			}
			tab.emu.ScrollViewport(lines)
			app.dirty.Store(true)
		}
		return 0

	case wmClose:
		app.closeAllTabs()
		procPostQuitMessage.Call(0)
		return 0

	case wmDestroy:
		procPostQuitMessage.Call(0)
		return 0
	}

	r, _, _ := procDefWindowProcW.Call(hwnd, uintptr(msg), wParam, lParam)
	return r
}

func (app *appState) uiScale() float32 {
	if app.dpi <= 0 {
		return 1.0
	}
	return app.dpi / 96.0
}

func (app *appState) tabBarHeight() float32 {
	return 30.0 * app.uiScale()
}

func (app *appState) logBarHeight(tab *tabSession) float32 {
	if tab != nil && tab.logState.active {
		return 28.0 * app.uiScale()
	}
	return 0
}

func (app *appState) statusBarHeight() float32 {
	return 26.0 * app.uiScale()
}

func (app *appState) paddingX() float32 {
	return 8.0 * app.uiScale()
}

func (app *appState) calcGridDimsForTab(tab *tabSession) (int, int) {
	cw, ch := app.renderer.CellSize()
	if cw <= 0 {
		cw = 8
	}
	if ch <= 0 {
		ch = 16
	}
	usableW := float32(app.width) - 2*app.paddingX()
	usableH := float32(app.height) - app.tabBarHeight() - app.logBarHeight(tab) - app.statusBarHeight() - 4*app.uiScale()
	cols := int(usableW / cw)
	rows := int(usableH / ch)
	if cols < 20 {
		cols = 20
	}
	if rows < 5 {
		rows = 5
	}
	return cols, rows
}

func (app *appState) currentTab() *tabSession {
	if len(app.tabs) == 0 || app.activeTab < 0 || app.activeTab >= len(app.tabs) {
		return nil
	}
	return app.tabs[app.activeTab]
}

func (app *appState) isProdActive() bool {
	app.kubeMu.RLock()
	ctxName := app.kubeStatus.CurrentContext
	app.kubeMu.RUnlock()
	return app.cfg.Settings.IsProdContext(ctxName)
}

func (app *appState) buildSessionEnv(tab *tabSession) map[string]string {
	binDir := filepath.Dir(app.cfg.BusyBoxPath)
	toolsDir, err := config.EnsureViTool(app.cfg.BusyBoxPath)
	if err != nil {
		log.Printf("EnsureViTool warning: %v", err)
	}

	// FR-FIX-01 & FR-FIX-02: Prepend resolved kubectl.exe dir and bin/tools at front of PATH
	boundVer := ""
	if tab != nil && tab.kubectlVersion != "" {
		boundVer = tab.kubectlVersion
	}
	app.kubeMu.RLock()
	curCtx := app.kubeStatus.CurrentContext
	app.kubeMu.RUnlock()
	for _, cl := range app.cfg.Settings.Clusters {
		if cl.Context != "" && strings.EqualFold(cl.Context, curCtx) && cl.Kubectl != "" {
			boundVer = cl.Kubectl
			break
		}
	}
	kubectlExe := config.ResolveKubectlExe(app.cfg.AppDir, app.cfg.Settings, boundVer)
	pathParts := make([]string, 0, 4)
	if filepath.IsAbs(kubectlExe) {
		pathParts = append(pathParts, filepath.Dir(kubectlExe))
	}
	if toolsDir != "" {
		pathParts = append(pathParts, toolsDir)
	}
	pathParts = append(pathParts, binDir, os.Getenv("PATH"))

	env := map[string]string{
		"SHELL":       app.cfg.BusyBoxPath,
		"KUBE_EDITOR": "vi.exe",
		"EDITOR":      "vi.exe",
		"TERM":        "xterm-256color",
		"COLORTERM":   "truecolor",
		"LANG":        "C.UTF-8",
		"LC_ALL":      "C.UTF-8",
		"PATH":        strings.Join(pathParts, ";"),
	}
	if app.cfg.InitScriptPath != "" {
		if _, err := os.Stat(app.cfg.InitScriptPath); err == nil {
			env["ENV"] = app.cfg.InitScriptPath
		}
	}
	if tab != nil && tab.kubeConfig != "" {
		env["KUBECONFIG"] = tab.kubeConfig
	}
	return env
}

func (app *appState) startPTYForTab(tab *tabSession) error {
	cols, rows := app.calcGridDimsForTab(tab)
	resolvedWD, wdWarn := config.ResolveWorkDir(tab.workDir, app.cfg.AppDir)
	if wdWarn != "" {
		tab.emu.Write([]byte("\x1b[33m[KubeTerm] " + wdWarn + "\x1b[0m\r\n"))
	}
	sess, err := pty.StartSession(pty.SessionConfig{
		ShellPath: app.cfg.BusyBoxPath,
		Args:      []string{"sh", "-l"},
		WorkDir:   resolvedWD,
		Cols:      uint16(cols),
		Rows:      uint16(rows),
		ConPTYDir: app.cfg.ConPTYDir,
		Env:       app.buildSessionEnv(tab),
	})
	if err != nil {
		return err
	}
	tab.pty = sess
	if cmd := strings.TrimSpace(tab.startupCommand); cmd != "" {
		// FR-SES-03: Inject startup command into interactive shell; user remains at prompt after exit/Ctrl+C
		go func(s *pty.ConPTYSession, c string) {
			time.Sleep(150 * time.Millisecond)
			_, _ = s.Write([]byte(c + "\r"))
		}(sess, cmd)
	}
	tab.exited = false
	tab.exitCode = 0

	tab.emu.SetCallbacks(
		func(reply []byte) {
			if tab.pty != nil {
				_, _ = tab.pty.Write(reply)
			}
		},
		func(title string) {
			tab.title = title
			procPostMessageW.Call(app.hwnd, wmAppTitleChanged, 0, 0)
		},
	)

	// Background PTY reader + exit monitor (FR-P2-02: preserve screen on exit)
	go func(t *tabSession, s *pty.ConPTYSession) {
		buf := make([]byte, 16384)
		for {
			n, rerr := s.Read(buf)
			if n > 0 {
				t.emu.Write(buf[:n])
				app.dirty.Store(true)
			}
			if rerr != nil {
				break
			}
		}
		code, _ := s.Wait()
		if t.pty == s {
			t.exited = true
			t.exitCode = code
			procPostMessageW.Call(app.hwnd, wmAppTabExited, 0, 0)
		}
	}(tab, sess)

	return nil
}

func (app *appState) newTab() error {
	app.nextTabID++
	cols, rows := app.calcGridDimsForTab(nil)

	// FR-P0-03: Create per-tab derived session kubeconfig
	var derivedKubeCfg string
	paths := kube.ConfigPaths()
	if len(paths) > 0 {
		app.kubeMu.RLock()
		ctxName := app.kubeStatus.CurrentContext
		app.kubeMu.RUnlock()
		if p, err := config.CreateSessionKubeconfig("", ctxName, app.nextTabID, paths[0]); err == nil {
			derivedKubeCfg = p
		}
	}

	tab := &tabSession{
		id:         app.nextTabID,
		title:      "本地 Shell",
		emu:        terminal.NewEmulator(cols, rows, app.cfg.ScrollbackLimit),
		kubeConfig: derivedKubeCfg,
	}

	if err := app.startPTYForTab(tab); err != nil {
		config.RemoveSessionKubeconfig(derivedKubeCfg)
		return err
	}

	app.tabs = append(app.tabs, tab)
	app.activeTab = len(app.tabs) - 1
	app.dismissTransientOverlays()
	app.syncWindowTitle()
	app.dirty.Store(true)
	return nil
}

func (app *appState) newTabFromSession(sp config.SessionProfile) error {
	app.nextTabID++
	cols, rows := app.calcGridDimsForTab(nil)

	derivedKubeCfg, err := config.DeriveSessionKubeconfig("", sp.ClusterSlug, sp.Context, sp.Namespace, app.nextTabID)
	if err != nil {
		app.showToast("无法加载集群配置: " + err.Error())
	}

	title := sp.Name
	if title == "" {
		title = "本地 Shell"
	}
	serverURL := ""
	for _, cl := range config.LoadClustersV4("") {
		if cl.Slug == sp.ClusterSlug {
			serverURL = cl.Server
			break
		}
	}
	kVer := sp.Kubectl
	if kVer == "" {
		kVer = app.cfg.Settings.DefaultKubectl
	}
	tab := &tabSession{
		id:               app.nextTabID,
		title:            title,
		sessionName:      sp.Name,
		emu:              terminal.NewEmulator(cols, rows, app.cfg.ScrollbackLimit),
		kubeConfig:       derivedKubeCfg,
		workDir:          sp.WorkDir,
		startupCommand:   sp.StartupCommand,
		kubectlVersion:   kVer,
		clusterContext:   sp.Context,
		clusterNamespace: sp.Namespace,
		clusterServer:    serverURL,
	}

	if err := app.startPTYForTab(tab); err != nil {
		config.RemoveSessionKubeconfig(derivedKubeCfg)
		return err
	}

	app.tabs = append(app.tabs, tab)
	app.activeTab = len(app.tabs) - 1
	app.dismissTransientOverlays()
	app.syncWindowTitle()
	app.dirty.Store(true)
	return nil
}

func (app *appState) newLogFollowTab() {
	app.nextTabID++
	cols, rows := app.calcGridDimsForTab(&tabSession{logState: logTabState{active: true}})
	tab := &tabSession{
		id:    app.nextTabID,
		title: "Logs",
		emu:   terminal.NewEmulator(cols, rows, app.cfg.ScrollbackLimit),
		logState: logTabState{
			active:        true,
			promptVisible: true,
		},
	}
	tab.emu.Write([]byte("\x1b[36m[KubeTerm Logs] 请输入 Pod 名称（或 deploy/<name>）并按 Enter 开始追踪，Esc 取消。\x1b[0m\r\n"))
	app.tabs = append(app.tabs, tab)
	app.activeTab = len(app.tabs) - 1
	app.dismissTransientOverlays()
	app.syncWindowTitle()
	app.dirty.Store(true)
}

func (app *appState) startLogStream(tab *tabSession, target string) {
	if tab == nil || strings.TrimSpace(target) == "" {
		return
	}
	target = strings.TrimSpace(target)
	tab.logState.target = target
	tab.logState.promptVisible = false
	tab.title = "log:" + truncateRunes(target, 10)
	tab.exited = false

	app.kubeMu.RLock()
	ns := app.kubeStatus.Namespace
	app.kubeMu.RUnlock()

	opts := logs.Options{
		KubectlPath: app.cfg.KubectlPath,
		KubeConfig:  tab.kubeConfig,
		Namespace:   ns,
		Target:      target,
		Previous:    tab.logState.previous,
		TailLines:   200,
	}
	if tab.logState.containerIdx >= 0 && tab.logState.containerIdx < len(tab.logState.containers) {
		opts.Container = tab.logState.containers[tab.logState.containerIdx]
	}

	if tab.logState.streamer != nil {
		tab.logState.streamer.Stop()
	}
	streamer := logs.NewStreamer(opts)
	tab.logState.streamer = streamer

	// Discover containers asynchronously
	go func(t *tabSession, o logs.Options) {
		if list, err := logs.ListContainers(context.Background(), o); err == nil && len(list) > 0 {
			t.logState.containers = list
			app.dirty.Store(true)
		}
	}(tab, opts)

	streamer.Start(
		func(chunk []byte) {
			if !tab.logState.paused {
				tab.emu.ResetScroll()
			}
			tab.emu.Write(chunk)
			app.dirty.Store(true)
		},
		func(err error) {
			tab.exited = true
			if err != nil {
				tab.exitCode = 1
				tab.emu.Write([]byte("\r\n\x1b[31m[Logs Error] " + err.Error() + "\x1b[0m\r\n"))
			} else {
				tab.exitCode = 0
			}
			procPostMessageW.Call(app.hwnd, wmAppTabExited, 0, 0)
		},
	)
	app.syncWindowTitle()
	app.dirty.Store(true)
}

func (app *appState) restartTab(tab *tabSession) {
	if tab == nil {
		return
	}
	if tab.logState.active {
		if tab.logState.target != "" {
			app.startLogStream(tab, tab.logState.target)
		}
		return
	}
	if tab.pty != nil {
		_ = tab.pty.Close()
		tab.pty = nil
	}
	tab.emu.Write([]byte("\r\n\x1b[32m[KubeTerm] 正在重新启动会话...\x1b[0m\r\n"))
	if err := app.startPTYForTab(tab); err != nil {
		tab.emu.Write([]byte("\r\n\x1b[31m[重启失败] " + err.Error() + "\x1b[0m\r\n"))
	}
	app.dirty.Store(true)
}

func (app *appState) closeTab(idx int) {
	if idx < 0 || idx >= len(app.tabs) {
		return
	}
	t := app.tabs[idx]
	if t.logState.streamer != nil {
		t.logState.streamer.Stop()
	}
	if t.pty != nil {
		_ = t.pty.Close()
	}
	config.RemoveSessionKubeconfig(t.kubeConfig)

	app.tabs = append(app.tabs[:idx], app.tabs[idx+1:]...)
	if len(app.tabs) == 0 {
		procPostQuitMessage.Call(0)
		return
	}
	if app.activeTab >= len(app.tabs) {
		app.activeTab = len(app.tabs) - 1
	}
	app.dismissTransientOverlays()
	app.syncWindowTitle()
	app.dirty.Store(true)
}

func (app *appState) closeAllTabs() {
	for _, t := range app.tabs {
		if t == nil {
			continue
		}
		if t.logState.streamer != nil {
			t.logState.streamer.Stop()
		}
		if t.pty != nil {
			_ = t.pty.Close()
		}
		config.RemoveSessionKubeconfig(t.kubeConfig)
	}
	app.tabs = nil
}

func (app *appState) resizeAllTabs() {
	for _, t := range app.tabs {
		cols, rows := app.calcGridDimsForTab(t)
		t.emu.Resize(cols, rows)
		if t.pty != nil && !t.exited {
			_ = t.pty.Resize(uint16(cols), uint16(rows))
		}
	}
}

func (app *appState) syncWindowTitle() {
	title := "KubeTerm"
	if tab := app.currentTab(); tab != nil && tab.title != "" {
		title = "KubeTerm - " + tab.title
	}
	ptr, _ := windows.UTF16PtrFromString(title)
	procSetWindowTextW.Call(app.hwnd, uintptr(unsafe.Pointer(ptr)))
}

func (app *appState) showToast(msg string) {
	app.toastMsg = msg
	app.toastUntil = time.Now().Add(3 * time.Second)
	app.dirty.Store(true)
}

func (app *appState) exportCurrentTabLog() {
	tab := app.currentTab()
	if tab == nil {
		return
	}
	dir := filepath.Join(config.UserConfigDir(), "exports")
	_ = os.MkdirAll(dir, 0o755)
	filename := fmt.Sprintf("kubeterm-%s.log", time.Now().Format("20060102-150405"))
	fullPath := filepath.Join(dir, filename)
	if err := os.WriteFile(fullPath, []byte(tab.emu.ExportBufferText()), 0o644); err != nil {
		app.showToast("导出失败: " + err.Error())
		return
	}
	app.showToast("已导出日志: " + fullPath)
}

func (app *appState) currentModifiers() terminal.Modifiers {
	var m terminal.Modifiers
	if isKeyDown(vkShift) {
		m |= terminal.ModShift
	}
	if isKeyDown(vkControl) {
		m |= terminal.ModCtrl
	}
	if isKeyDown(vkMenu) {
		m |= terminal.ModAlt
	}
	return m
}

func isKeyDown(vk int) bool {
	st, _, _ := procGetKeyState.Call(uintptr(vk))
	return (uint16(st) & 0x8000) != 0
}

func (app *appState) handleKeyDown(vk uint32) bool {
	mods := app.currentModifiers()
	tab := app.currentTab()
	if tab == nil {
		return false
	}

	// Ctrl+, opens Singleton Standalone Settings Window (PRD v3.0)
	if mods == terminal.ModCtrl && vk == vkOemComma {
		app.openSettingsWindow()
		return true
	}

	// Global Ctrl+Shift shortcuts
	if mods&terminal.ModCtrl != 0 && mods&terminal.ModShift != 0 {
		switch vk {
		case 'T':
			if err := app.newTab(); err != nil {
				log.Printf("newTab failed: %v", err)
			}
			return true
		case 'W', 'Q':
			app.closeTab(app.activeTab)
			return true
		case 'F':
			// FR-P1-01: Toggle in-terminal scrollback search
			app.search.visible = !app.search.visible
			if app.search.visible {
				app.runSearch()
			}
			app.dirty.Store(true)
			return true
		case 'L':
			// FR-P1-04: Open dedicated log follow tab
			app.newLogFollowTab()
			return true
		case 'D':
			app.splitActive = !app.splitActive
			if app.splitActive && len(app.tabs) < 2 {
				_ = app.newTab()
			}
			app.dirty.Store(true)
			return true
		case 'E':
			app.exportCurrentTabLog()
			return true
		case 'V':
			app.requestPasteClipboard()
			return true
		case 'C':
			if tab.emu.HasSelection() {
				_ = setClipboardText(app.hwnd, tab.emu.SelectedText())
				tab.emu.ClearSelection()
				app.dirty.Store(true)
			}
			return true
		}
	}

	// Ctrl+Tab switch tab
	if mods&terminal.ModCtrl != 0 && mods&terminal.ModShift == 0 && vk == terminal.VKTab {
		if len(app.tabs) > 1 {
			app.activeTab = (app.activeTab + 1) % len(app.tabs)
			app.dismissTransientOverlays()
			app.syncWindowTitle()
			app.dirty.Store(true)
		}
		return true
	}

	// FR-P0-04: Multi-line paste confirmation modal handling
	if app.pasteConfirm.visible {
		switch vk {
		case terminal.VKReturn:
			txt := app.pasteConfirm.text
			app.pasteConfirm = pasteConfirmOverlay{}
			app.commitPaste(txt)
			app.dirty.Store(true)
			return true
		case terminal.VKEscape:
			app.pasteConfirm = pasteConfirmOverlay{}
			app.dirty.Store(true)
			return true
		}
		return true
	}

	// FR-P2-01: Production dangerous command confirmation handling
	if app.prodConfirm.visible {
		switch vk {
		case terminal.VKReturn:
			app.prodConfirm = prodConfirmOverlay{}
			if tab.pty != nil && !tab.exited {
				_, _ = tab.pty.Write([]byte{'\r'})
			}
			app.dirty.Store(true)
			return true
		case terminal.VKEscape:
			app.prodConfirm = prodConfirmOverlay{}
			app.dirty.Store(true)
			return true
		}
		return true
	}

	// FR-P1-04: Log tab pod target prompt
	if tab.logState.active && tab.logState.promptVisible {
		switch vk {
		case terminal.VKReturn:
			app.startLogStream(tab, tab.logState.promptInput)
			return true
		case terminal.VKEscape:
			app.closeTab(app.activeTab)
			return true
		case terminal.VKBack:
			rs := []rune(tab.logState.promptInput)
			if len(rs) > 0 {
				tab.logState.promptInput = string(rs[:len(rs)-1])
				app.dirty.Store(true)
			}
			return true
		}
		return false
	}

	// FR-P1-01: Search bar keyboard navigation
	if app.search.visible {
		if mods == terminal.ModAlt && vk == 'C' {
			app.search.caseSensitive = !app.search.caseSensitive
			app.runSearch()
			app.dirty.Store(true)
			return true
		}
		if mods == terminal.ModAlt && vk == 'R' {
			app.search.useRegex = !app.search.useRegex
			app.runSearch()
			app.dirty.Store(true)
			return true
		}
		switch vk {
		case terminal.VKEscape:
			app.search.visible = false
			app.dirty.Store(true)
			return true
		case terminal.VKReturn:
			if len(app.search.matches) > 0 {
				if mods&terminal.ModShift != 0 {
					app.search.activeIdx = (app.search.activeIdx - 1 + len(app.search.matches)) % len(app.search.matches)
				} else {
					app.search.activeIdx = (app.search.activeIdx + 1) % len(app.search.matches)
				}
				tab.emu.ScrollToAbsoluteLine(app.search.matches[app.search.activeIdx].AbsLine)
				app.dirty.Store(true)
			}
			return true
		case terminal.VKBack:
			rs := []rune(app.search.query)
			if len(rs) > 0 {
				app.search.query = string(rs[:len(rs)-1])
				app.runSearch()
				app.dirty.Store(true)
			}
			return true
		}
		return false
	}

	// FR-P2-02: Exited session one-key restart
	if tab.exited {
		if vk == terminal.VKReturn {
			app.restartTab(tab)
			return true
		}
		return false
	}

	// Smart Ctrl+C (FR-P0-01): copy if selection exists, otherwise send 0x03 (ETX) to ConPTY
	if mods == terminal.ModCtrl && vk == 'C' {
		if tab.emu.HasSelection() {
			_ = setClipboardText(app.hwnd, tab.emu.SelectedText())
			tab.emu.ClearSelection()
			app.dirty.Store(true)
			return true
		}
		if tab.pty != nil {
			_, _ = tab.pty.Write([]byte{0x03})
		}
		app.dismissCompletion()
		return true
	}

	// Ctrl+V paste (with multi-line safety check)
	if mods == terminal.ModCtrl && vk == 'V' {
		app.requestPasteClipboard()
		return true
	}

	// Completion overlay navigation (FR-P1-03)
	if app.comp.visible && len(app.comp.candidates) > 0 {
		switch vk {
		case terminal.VKDown:
			app.comp.selected = (app.comp.selected + 1) % len(app.comp.candidates)
			app.dirty.Store(true)
			return true
		case terminal.VKUp:
			app.comp.selected = (app.comp.selected - 1 + len(app.comp.candidates)) % len(app.comp.candidates)
			app.dirty.Store(true)
			return true
		case terminal.VKEscape:
			app.dismissCompletion()
			return true
		case terminal.VKReturn, terminal.VKTab:
			app.acceptCompletion()
			return true
		}
	}

	// FR-P2-01 & v3.0 ReadOnly/Audit hooks on Enter
	if vk == terminal.VKReturn && mods == 0 && tab.pty != nil {
		line := tab.emu.CurrentLineBeforeCursor()
		app.kubeMu.RLock()
		curCtx := app.kubeStatus.CurrentContext
		curNS := app.kubeStatus.Namespace
		app.kubeMu.RUnlock()

		if app.cfg.Settings.IsReadOnlyContext(curCtx) {
			if blockedCmd, blocked := config.MatchReadOnlyViolation(line); blocked {
				app.showToast("[只读保护] 已阻断写操作: " + truncateRunes(blockedCmd, 45))
				return true
			}
		}
		if app.isProdActive() {
			if cmdStr, dangerous := config.MatchDangerousCommand(line, app.cfg.Settings.DangerKeywords...); dangerous {
				app.prodConfirm = prodConfirmOverlay{
					visible: true,
					command: cmdStr,
				}
				app.dismissCompletion()
				app.dirty.Store(true)
				return true
			}
		}
		if app.cfg.Settings.AuditLog && strings.TrimSpace(line) != "" {
			go config.AppendAuditLog(curCtx, curNS, line)
		}
	}

	// Trigger kubectl completion on Tab
	if vk == terminal.VKTab && mods == 0 && app.compProv != nil && tab.pty != nil {
		line := tab.emu.CurrentLineBeforeCursor()
		if q, ok := completion.ExtractKubectlQuery(line); ok {
			app.triggerCompletion(tab, q)
			return true
		}
	}

	if tab.pty == nil {
		return false
	}

	seq := terminal.EncodeKey(vk, mods, tab.emu.AppCursorKeys())
	if len(seq) > 0 {
		tab.emu.ResetScroll()
		_, _ = tab.pty.Write(seq)
		if vk == terminal.VKReturn || vk == terminal.VKEscape {
			app.dismissCompletion()
		}
		return true
	}
	return false
}

func (app *appState) handleChar(r rune) {
	tab := app.currentTab()
	if tab == nil || r < 0x20 {
		return
	}
	mods := app.currentModifiers()
	if mods&terminal.ModCtrl != 0 && mods&terminal.ModAlt == 0 {
		return
	}

	if app.pasteConfirm.visible || app.prodConfirm.visible {
		return
	}

	if tab.logState.active && tab.logState.promptVisible {
		tab.logState.promptInput += string(r)
		app.dirty.Store(true)
		return
	}

	if app.search.visible {
		app.search.query += string(r)
		app.runSearch()
		app.dirty.Store(true)
		return
	}

	if tab.exited || tab.pty == nil {
		return
	}

	tab.emu.ResetScroll()
	tab.emu.ClearSelection()
	_, _ = tab.pty.Write(terminal.EncodeChar(r, mods))

	if r == ' ' && app.compProv != nil {
		line := tab.emu.CurrentLineBeforeCursor() + " "
		if q, ok := completion.ExtractKubectlQuery(line); ok {
			app.triggerCompletion(tab, q)
		} else {
			app.dismissCompletion()
		}
	} else if app.comp.visible {
		app.dismissCompletion()
	}
}

func (app *appState) runSearch() {
	tab := app.currentTab()
	if tab == nil || app.search.query == "" {
		app.search.matches = nil
		app.search.activeIdx = 0
		app.search.errMsg = ""
		return
	}
	matches, err := tab.emu.Search(app.search.query, app.search.caseSensitive, app.search.useRegex)
	if err != nil {
		app.search.matches = nil
		app.search.errMsg = "regex error"
		return
	}
	app.search.errMsg = ""
	app.search.matches = matches
	if len(matches) > 0 {
		app.search.activeIdx = len(matches) - 1
		tab.emu.ScrollToAbsoluteLine(matches[app.search.activeIdx].AbsLine)
	} else {
		app.search.activeIdx = 0
	}
}

func (app *appState) triggerCompletion(tab *tabSession, q completion.Query) {
	app.compProv.QueryAsync(q, tab.kubeConfig, func(resQ completion.Query, cands []completion.Candidate) {
		app.compMu.Lock()
		if len(cands) == 0 {
			app.pendingComp = &completionOverlay{visible: false}
		} else {
			app.pendingComp = &completionOverlay{
				visible:    true,
				query:      resQ,
				candidates: cands,
				selected:   0,
			}
		}
		app.compMu.Unlock()
		procPostMessageW.Call(app.hwnd, wmAppCompletionReady, 0, 0)
	})
}

func (app *appState) acceptCompletion() {
	tab := app.currentTab()
	if tab == nil || tab.pty == nil || !app.comp.visible || len(app.comp.candidates) == 0 {
		app.dismissCompletion()
		return
	}
	cand := app.comp.candidates[app.comp.selected]
	suffix := cand.Value
	if app.comp.query.Prefix != "" && strings.HasPrefix(cand.Value, app.comp.query.Prefix) {
		suffix = cand.Value[len(app.comp.query.Prefix):]
	}
	if suffix != "" {
		_, _ = tab.pty.Write([]byte(suffix + " "))
	}
	app.dismissCompletion()
}

func (app *appState) dismissCompletion() {
	if app.compProv != nil {
		app.compProv.Cancel()
	}
	if app.comp.visible {
		app.comp.visible = false
		app.comp.candidates = nil
		app.dirty.Store(true)
	}
}

func (app *appState) dismissTransientOverlays() {
	app.sessionPopupVisible = false
	app.dismissCompletion()
	app.search.visible = false
	app.pasteConfirm = pasteConfirmOverlay{}
	app.prodConfirm = prodConfirmOverlay{}
}

// FR-P0-04: Multi-line paste safety confirmation
func (app *appState) requestPasteClipboard() {
	tab := app.currentTab()
	if tab == nil || tab.pty == nil || tab.exited {
		return
	}
	txt := getClipboardText(app.hwnd)
	if txt == "" {
		return
	}
	normalized := strings.ReplaceAll(txt, "\r\n", "\n")
	normalized = strings.ReplaceAll(normalized, "\r", "\n")
	parts := strings.Split(normalized, "\n")
	if app.cfg.Settings.MultilinePasteConfirm && len(parts) >= app.cfg.Settings.MultilinePasteThreshold && (strings.Contains(txt, "\n") || strings.Contains(txt, "\r")) {
		p1 := truncateRunes(strings.TrimSpace(parts[0]), 60)
		p2 := ""
		if len(parts) > 1 {
			p2 = truncateRunes(strings.TrimSpace(parts[1]), 60)
		}
		app.pasteConfirm = pasteConfirmOverlay{
			visible:  true,
			text:     txt,
			lines:    len(parts),
			preview1: p1,
			preview2: p2,
		}
		app.dirty.Store(true)
		return
	}
	app.commitPaste(txt)
}

func (app *appState) commitPaste(txt string) {
	tab := app.currentTab()
	if tab == nil || tab.pty == nil || tab.exited || txt == "" {
		return
	}
	tab.emu.ResetScroll()
	_, _ = tab.pty.Write(terminal.EncodePaste(txt, app.cfg.Settings.BracketedPaste && tab.emu.BracketedPaste()))
}

func (app *appState) handleLButtonDown(x, y int32) {
	fx, fy := float32(x), float32(y)
	scale := app.uiScale()

	// 1. Click in top tab bar (v5.0 Section 5.1(2): blue active border, overflow fade, pinned '+' & SETTINGS)
	if fy < app.tabBarHeight() {
		gearX := float32(app.width) - 96*scale
		if fx >= gearX {
			app.sessionPopupVisible = false
			app.openSettingsWindow()
			return
		}
		tabW := float32(142.0) * scale
		maxTabAreaRight := gearX - 36*scale
		plusX := 6*scale + float32(len(app.tabs))*(tabW+4*scale)
		if plusX > maxTabAreaRight {
			plusX = maxTabAreaRight
		}
		if fx >= plusX && fx <= plusX+28*scale {
			if app.sessionPopupVisible {
				app.sessionPopupVisible = false
			} else {
				items, _ := config.LoadSessions("")
				app.sessionPopupItems = items
				app.sessionPopupVisible = true
			}
			app.dirty.Store(true)
			return
		}
		if fx < plusX {
			idx := int((fx - 6*scale) / (tabW + 4*scale))
			if idx >= 0 && idx < len(app.tabs) {
				tx := 6*scale + float32(idx)*(tabW+4*scale)
				if fx >= tx+tabW-24*scale && fx <= tx+tabW {
					app.closeTab(idx)
					return
				}
				app.activeTab = idx
				app.dismissTransientOverlays()
				app.syncWindowTitle()
				app.dirty.Store(true)
				return
			}
		}
		app.sessionPopupVisible = false
		app.dirty.Store(true)
		return
	}

	// 1.5 Click inside v4.0 Session Launcher Popup (FR-SES-03)
	if app.sessionPopupVisible {
		maxSes := len(app.sessionPopupItems)
		if maxSes > 8 {
			maxSes = 8
		}
		rowH := 26.0 * scale
		popW := 280.0 * scale
		popH := float32(maxSes+1)*rowH + 10*scale
		tabW := float32(148.0) * scale
		popX := 6*scale + float32(len(app.tabs))*(tabW+4*scale)
		if popX+popW > float32(app.width)-8*scale {
			popX = float32(app.width) - popW - 8*scale
		}
		popY := app.tabBarHeight() + 4*scale
		if fx >= popX && fx <= popX+popW && fy >= popY && fy <= popY+popH {
			rowIdx := int((fy - popY - 5*scale) / rowH)
			app.sessionPopupVisible = false
			if rowIdx >= 0 && rowIdx < maxSes {
				_ = app.newTabFromSession(app.sessionPopupItems[rowIdx])
			} else {
				_ = app.newTab()
			}
			return
		}
		app.sessionPopupVisible = false
		app.dirty.Store(true)
	}

	// 2. Click in log control bar (FR-P1-04)
	tab := app.currentTab()
	if tab != nil && tab.logState.active && fy < app.tabBarHeight()+app.logBarHeight(tab) {
		switch {
		case fx < 180*scale:
			// Cycle container
			if len(tab.logState.containers) > 1 {
				tab.logState.containerIdx = (tab.logState.containerIdx + 1) % len(tab.logState.containers)
				app.startLogStream(tab, tab.logState.target)
			}
		case fx < 310*scale:
			// Toggle --previous
			tab.logState.previous = !tab.logState.previous
			app.startLogStream(tab, tab.logState.target)
		case fx < 430*scale:
			// Pause/Resume auto-scroll
			tab.logState.paused = !tab.logState.paused
			app.dirty.Store(true)
		case fx < 560*scale:
			// Export .log
			app.exportCurrentTabLog()
		}
		return
	}

	// 2.5 Click inside Namespace quick-switch popup (FR-UI-07)
	if app.nsPopupVisible && len(app.nsPopupItems) > 0 {
		maxShow := len(app.nsPopupItems)
		if maxShow > 8 {
			maxShow = 8
		}
		rowH := 24.0 * scale
		popW := 220.0 * scale
		popH := float32(maxShow)*rowH + 8*scale
		popX := 160.0 * scale
		popY := float32(app.height) - app.statusBarHeight() - popH - 4*scale
		if fx >= popX && fx <= popX+popW && fy >= popY && fy <= popY+popH {
			idx := int((fy - popY - 4*scale) / rowH)
			if idx >= 0 && idx < maxShow {
				targetNS := app.nsPopupItems[idx]
				app.nsPopupVisible = false
				go func(ns string) {
					if err := kube.SwitchNamespace(context.Background(), app.cfg.KubectlPath, ns); err == nil {
						app.refreshKubeStatusAsync()
					}
				}(targetNS)
				app.dirty.Store(true)
				return
			}
		}
		app.nsPopupVisible = false
		app.dirty.Store(true)
	}

	// 2.6 Click on split divider to start drag resize
	if app.splitActive {
		divX := float32(app.width) * app.splitRatio
		if fx >= divX-5 && fx <= divX+5 {
			app.splitDragging = true
			procSetCapture.Call(app.hwnd)
			return
		}
	}

	// 3. Click in bottom status bar -> left area cycles Context, NS area opens Namespace picker
	if fy >= float32(app.height)-app.statusBarHeight() {
		if fx >= 150*scale && fx <= 340*scale {
			app.openNamespacePickerAsync()
		} else {
			app.cycleKubeContextAsync()
		}
		return
	}

	// 4. Start terminal text selection
	if tab == nil {
		return
	}
	r, c := app.pixelToCell(tab, fx, fy)
	app.dragging = true
	app.dragStartR = r
	app.dragStartC = c
	tab.emu.ClearSelection()
	procSetCapture.Call(app.hwnd)
	app.dirty.Store(true)
}

func (app *appState) handleMouseDrag(x, y int32) {
	tab := app.currentTab()
	if tab == nil {
		return
	}
	r, c := app.pixelToCell(tab, float32(x), float32(y))
	tab.emu.SetSelection(app.dragStartR, app.dragStartC, r, c)
	app.dirty.Store(true)
}

func (app *appState) pixelToCell(tab *tabSession, x, y float32) (int, int) {
	cw, ch := app.renderer.CellSize()
	if cw <= 0 {
		cw = 8
	}
	if ch <= 0 {
		ch = 16
	}
	col := int((x - app.paddingX()) / cw)
	row := int((y - app.tabBarHeight() - app.logBarHeight(tab) - 2*app.uiScale()) / ch)
	if col < 0 {
		col = 0
	}
	if row < 0 {
		row = 0
	}
	return row, col
}

func (app *appState) updateIMEAnchor() {
	tab := app.currentTab()
	if tab == nil {
		return
	}
	snap := tab.emu.Snapshot()
	cw, ch := app.renderer.CellSize()
	px := int32(app.paddingX() + float32(snap.CursorCol)*cw)
	py := int32(app.tabBarHeight() + app.logBarHeight(tab) + 2*app.uiScale() + float32(snap.CursorRow)*ch)
	setIMEPosition(app.hwnd, px, py)
}

func (app *appState) applySettingsLive(s config.Settings) {
	app.cfg.Settings = cloneSettings(s)
	app.theme = config.FindTheme(s.Theme, "")
	terminal.SetANSI16Palette(app.theme.ANSI16)
	app.renderer.SetGammaBlend(s.GammaBlend)
	_ = app.atlas.UpdateTypography(s.FontPath, s.FontSize, s.LineHeight, app.dpi)
	app.resizeAllTabs()
	app.dirty.Store(true)
}

func (app *appState) handleLButtonDblClk(x int32) {
	if !app.splitActive {
		return
	}
	divX := float32(app.width) * app.splitRatio
	if float32(x) >= divX-8 && float32(x) <= divX+8 {
		app.splitRatio = 0.5
		app.dirty.Store(true)
	}
}

func (app *appState) openNamespacePickerAsync() {
	tab := app.currentTab()
	var kc string
	if tab != nil {
		kc = tab.kubeConfig
	}
	go func() {
		list, err := kube.ListNamespaces(context.Background(), app.cfg.KubectlPath, kc)
		if err != nil || len(list) == 0 {
			return
		}
		app.nsMu.Lock()
		app.pendingNS = list
		app.nsMu.Unlock()
		procPostMessageW.Call(app.hwnd, wmAppNsListReady, 0, 0)
	}()
}

func (app *appState) refreshKubeStatusSync() {
	if st, err := kube.ReadStatus(); err == nil {
		app.kubeMu.Lock()
		app.kubeStatus = st
		app.kubeMu.Unlock()
	}
}

func (app *appState) refreshKubeStatusAsync() {
	go func() {
		st, err := kube.ReadStatus()
		if err != nil {
			return
		}
		app.kubeMu.Lock()
		changed := st.CurrentContext != app.kubeStatus.CurrentContext || st.Namespace != app.kubeStatus.Namespace || len(st.Contexts) != len(app.kubeStatus.Contexts)
		app.kubeStatus = st
		app.kubeMu.Unlock()
		if changed {
			procPostMessageW.Call(app.hwnd, wmAppKubeStatusReady, 0, 0)
		}
	}()
}

func (app *appState) cycleKubeContextAsync() {
	app.kubeMu.RLock()
	st := app.kubeStatus
	app.kubeMu.RUnlock()
	if len(st.Contexts) < 2 {
		return
	}
	nextIdx := 0
	for i, c := range st.Contexts {
		if c == st.CurrentContext {
			nextIdx = (i + 1) % len(st.Contexts)
			break
		}
	}
	target := st.Contexts[nextIdx]
	go func() {
		if err := kube.SwitchContext(context.Background(), app.cfg.KubectlPath, target); err == nil {
			app.refreshKubeStatusAsync()
		}
	}()
}

func (app *appState) renderNow() {
	tab := app.currentTab()
	if tab == nil || app.minimized {
		return
	}
	snap := tab.emu.Snapshot()
	if snap.SyncUpdating {
		return
	}

	cw, ch := app.renderer.CellSize()
	scale := app.uiScale()
	tabH := app.tabBarHeight()
	logH := app.logBarHeight(tab)
	statusH := app.statusBarHeight()
	padX := app.paddingX()
	originY := tabH + logH + 2*scale

	clearBG := app.theme.Background
	defaultFG := app.theme.Foreground
	selBG := app.theme.Selection
	cursorCol := app.theme.Cursor
	prodRed := [4]float32{0.878, 0.275, 0.275, 1.0}

	rects := make([]RectInstance, 0, 256)
	glyphs := make([]GlyphInstance, 0, snap.Rows*snap.Cols/2)

	// 1. Top Tab Bar
	rects = append(rects, RectInstance{
		PosX: 0, PosY: 0, Width: float32(app.width), Height: tabH,
		R: 0.082, G: 0.094, B: 0.118, A: 1.0,
	})
	gearX := float32(app.width) - 96*scale
	maxTabAreaRight := gearX - 36*scale
	tabW := 142.0 * scale
	overflowed := false
	for i, t := range app.tabs {
		tx := 6*scale + float32(i)*(tabW+4*scale)
		if tx >= maxTabAreaRight {
			overflowed = true
			break
		}
		drawW := tabW
		if tx+drawW > maxTabAreaRight {
			drawW = maxTabAreaRight - tx
			overflowed = true
		}
		bg := [4]float32{0.130, 0.145, 0.180, 1.0}
		fg := [4]float32{0.65, 0.69, 0.75, 1.0}
		if i == app.activeTab {
			// v5.0 Section 5.1(2): Active tab crisp blue border (#3B82F6)
			rects = append(rects, RectInstance{
				PosX: tx - 1, PosY: 3 * scale, Width: drawW + 2, Height: tabH - 4*scale,
				R: 0.231, G: 0.510, B: 0.965, A: 1.0, CornerRadiusPx: 6 * scale,
			})
			bg = [4]float32{0.175, 0.205, 0.265, 1.0}
			fg = [4]float32{0.96, 0.98, 1.0, 1.0}
		}
		rects = append(rects, RectInstance{
			PosX: tx, PosY: 4 * scale, Width: drawW, Height: tabH - 6*scale,
			R: bg[0], G: bg[1], B: bg[2], A: bg[3], CornerRadiusPx: 5 * scale,
		})
		dispTitle := t.sessionName
		if dispTitle == "" {
			dispTitle = t.title
		}
		if dispTitle == "" {
			dispTitle = "本地 Shell"
		}
		label := truncateRunes(dispTitle, 11)
		glyphs = app.appendTextGlyphs(glyphs, label, tx+8*scale, 6*scale, fg)
		if drawW >= 40*scale {
			glyphs = app.appendTextGlyphs(glyphs, "×", tx+drawW-18*scale, 6*scale, [4]float32{0.72, 0.76, 0.84, 1.0})
		}
	}
	if overflowed {
		// Right-edge linear fade mask on last visible tab (Section 5.1(2))
		for step := 0; step < 4; step++ {
			fxMask := maxTabAreaRight - float32(4-step)*8*scale
			alpha := float32(step+1) * 0.22
			rects = append(rects, RectInstance{
				PosX: fxMask, PosY: 2 * scale, Width: 8 * scale, Height: tabH - 4*scale,
				R: 0.082, G: 0.094, B: 0.118, A: alpha,
			})
		}
	}
	plusX := 6*scale + float32(len(app.tabs))*(tabW+4*scale)
	if plusX > maxTabAreaRight {
		plusX = maxTabAreaRight
	}
	rects = append(rects, RectInstance{
		PosX: plusX, PosY: 4 * scale, Width: 26 * scale, Height: tabH - 6*scale,
		R: 0.145, G: 0.165, B: 0.204, A: 1.0, CornerRadiusPx: 5 * scale,
	})
	glyphs = app.appendTextGlyphs(glyphs, "+", plusX+8*scale, 6*scale, defaultFG)
	// Pinned SETTINGS button (v5.0 Section 5.1(2))
	rects = append(rects, RectInstance{
		PosX: gearX, PosY: 4 * scale, Width: 88 * scale, Height: tabH - 6*scale,
		R: 0.145, G: 0.165, B: 0.204, A: 1.0, CornerRadiusPx: 5 * scale,
	})
	glyphs = app.appendTextGlyphs(glyphs, "⚙ SETTINGS", gearX+8*scale, 6*scale, [4]float32{0.231, 0.510, 0.965, 1.0})

	// 1.5 Optional Log Follow Control Bar (FR-P1-04)
	if tab.logState.active {
		rects = append(rects, RectInstance{
			PosX: 0, PosY: tabH, Width: float32(app.width), Height: logH,
			R: 0.125, G: 0.149, B: 0.192, A: 1.0,
		})
		cName := "default"
		if tab.logState.containerIdx >= 0 && tab.logState.containerIdx < len(tab.logState.containers) {
			cName = tab.logState.containers[tab.logState.containerIdx]
		}
		prevLbl := "--previous: OFF"
		if tab.logState.previous {
			prevLbl = "--previous: ON"
		}
		pauseLbl := "Pause Scroll"
		if tab.logState.paused {
			pauseLbl = "Resume Scroll"
		}
		barText := fmt.Sprintf(" Container: %s ▼   |   %s   |   %s   |   Export .log", cName, prevLbl, pauseLbl)
		glyphs = app.appendTextGlyphs(glyphs, barText, 8*scale, tabH+5*scale, [4]float32{0.6, 0.82, 0.96, 1.0})
	}

	// FR-P2-01: Production red warning border around terminal viewport
	isProd := app.isProdActive()
	if isProd {
		bw := 2 * scale
		vpTop := tabH + logH
		vpH := float32(app.height) - vpTop - statusH
		rects = append(rects,
			RectInstance{PosX: 0, PosY: vpTop, Width: float32(app.width), Height: bw, R: prodRed[0], G: prodRed[1], B: prodRed[2], A: 0.9},
			RectInstance{PosX: 0, PosY: vpTop + vpH - bw, Width: float32(app.width), Height: bw, R: prodRed[0], G: prodRed[1], B: prodRed[2], A: 0.9},
			RectInstance{PosX: 0, PosY: vpTop, Width: bw, Height: vpH, R: prodRed[0], G: prodRed[1], B: prodRed[2], A: 0.9},
			RectInstance{PosX: float32(app.width) - bw, PosY: vpTop, Width: bw, Height: vpH, R: prodRed[0], G: prodRed[1], B: prodRed[2], A: 0.9},
		)
	}

	// Precompute visible search match spans (FR-P1-01)
	topAbsLine := tab.emu.ViewportTopAbsLine()
	if app.search.visible && len(app.search.matches) > 0 {
		for idx, m := range app.search.matches {
			visRow := m.AbsLine - topAbsLine
			if visRow < 0 || visRow >= snap.Rows {
				continue
			}
			mx := padX + float32(m.StartCol)*cw
			my := originY + float32(visRow)*ch
			mw := float32(maxInt(m.EndCol-m.StartCol, 1)) * cw
			col := [4]float32{0.898, 0.753, 0.482, 0.35}
			if idx == app.search.activeIdx {
				col = [4]float32{0.960, 0.620, 0.145, 0.65}
			}
			rects = append(rects, RectInstance{
				PosX: mx, PosY: my, Width: mw, Height: ch,
				R: col[0], G: col[1], B: col[2], A: col[3],
			})
		}
	}

	// 2. Terminal Cell Grid + Render-Time K8s Semantic Highlighting
	for r := 0; r < snap.Rows; r++ {
		row := snap.Lines[r]
		py := originY + float32(r)*ch

		var hlOverrides map[int]highlight.RGBA
		if app.cfg.Settings.HighlightEnabled && app.hlEngine != nil && !snap.InAltScreen {
			var lineBuilder strings.Builder
			colOffsets := make([]int, len(row))
			for c, cell := range row {
				if cell.Width == 0 {
					colOffsets[c] = -1
					continue
				}
				colOffsets[c] = lineBuilder.Len()
				chRune := cell.Rune
				if chRune == 0 {
					chRune = ' '
				}
				lineBuilder.WriteRune(chRune)
			}
			hlOverrides = app.hlEngine.MatchColumns(lineBuilder.String(), len(row), colOffsets)
		}

		for c := 0; c < len(row); c++ {
			cell := row[c]
			if cell.Width == 0 {
				continue
			}
			px := padX + float32(c)*cw
			cellSpanW := cw * float32(cell.Width)

			fg := cell.FG.ToRGBA(defaultFG)
			bg := cell.BG.ToRGBA(clearBG)
			hasBG := cell.BG.Kind != terminal.ColorDefault

			if cell.FG.Kind == terminal.ColorDefault && hlOverrides != nil {
				if ov, ok := hlOverrides[c]; ok {
					fg = [4]float32{ov[0], ov[1], ov[2], ov[3]}
				}
			}
			if cell.Attr&terminal.AttrInverse != 0 {
				fg, bg = bg, fg
				hasBG = true
			}
			if hasBG {
				rects = append(rects, RectInstance{
					PosX: px, PosY: py, Width: cellSpanW, Height: ch,
					R: bg[0], G: bg[1], B: bg[2], A: bg[3],
				})
			}
			if snap.Selection.Contains(r, c) {
				rects = append(rects, RectInstance{
					PosX: px, PosY: py, Width: cellSpanW, Height: ch,
					R: selBG[0], G: selBG[1], B: selBG[2], A: selBG[3],
				})
			}
			if cell.Rune != 0 && cell.Rune != ' ' {
				gm := app.atlas.Lookup(cell.Rune)
				if !gm.Empty {
					glyphs = append(glyphs, GlyphInstance{
						PosX:   px + gm.OffsetX,
						PosY:   py + gm.OffsetY,
						Width:  gm.Width,
						Height: gm.Height,
						U0:     gm.U0, V0: gm.V0,
						U1:     gm.U1, V1: gm.V1,
						R:      fg[0], G: fg[1], B: fg[2], A: fg[3],
					})
				}
			}
		}
	}

	// 3. Cursor + hollow unfocused outline (FR-UI-03) + live IME anchor sync (FR-P0-04)
	if snap.CursorVisible && !tab.exited && snap.CursorRow >= 0 && snap.CursorRow < snap.Rows {
		cx := padX + float32(snap.CursorCol)*cw
		cy := originY + float32(snap.CursorRow)*ch
		if !app.focused {
			// 1px hollow outline cursor when unfocused
			b := 1.0 * scale
			rects = append(rects,
				RectInstance{PosX: cx, PosY: cy, Width: cw, Height: b, R: cursorCol[0], G: cursorCol[1], B: cursorCol[2], A: 0.75},
				RectInstance{PosX: cx, PosY: cy + ch - b, Width: cw, Height: b, R: cursorCol[0], G: cursorCol[1], B: cursorCol[2], A: 0.75},
				RectInstance{PosX: cx, PosY: cy, Width: b, Height: ch, R: cursorCol[0], G: cursorCol[1], B: cursorCol[2], A: 0.75},
				RectInstance{PosX: cx + cw - b, PosY: cy, Width: b, Height: ch, R: cursorCol[0], G: cursorCol[1], B: cursorCol[2], A: 0.75},
			)
		} else if !app.cfg.Settings.CursorBlink || app.cursorBlinkOn {
			style := snap.CursorStyle
			switch app.cfg.Settings.CursorStyle {
			case "beam":
				style = terminal.CursorBar
			case "underline":
				style = terminal.CursorUnderline
			}
			switch style {
			case terminal.CursorBar:
				rects = append(rects, RectInstance{
					PosX: cx, PosY: cy, Width: 2 * scale, Height: ch,
					R: cursorCol[0], G: cursorCol[1], B: cursorCol[2], A: cursorCol[3],
				})
			case terminal.CursorUnderline:
				rects = append(rects, RectInstance{
					PosX: cx, PosY: cy + ch - 2*scale, Width: cw, Height: 2 * scale,
					R: cursorCol[0], G: cursorCol[1], B: cursorCol[2], A: cursorCol[3],
				})
			default:
				rects = append(rects, RectInstance{
					PosX: cx, PosY: cy, Width: cw, Height: ch,
					R: cursorCol[0], G: cursorCol[1], B: cursorCol[2], A: 0.45,
				})
			}
		}
		setIMEPosition(app.hwnd, int32(cx), int32(cy))
	}

	// 3.5 Split divider highlight (FR-UI-07)
	if app.splitActive {
		divX := float32(app.width) * app.splitRatio
		divW := 2 * scale
		divCol := [4]float32{0.25, 0.29, 0.36, 0.85}
		if app.splitHover || app.splitDragging {
			divCol = app.theme.Accent
			divW = 3 * scale
		}
		rects = append(rects, RectInstance{
			PosX: divX - divW*0.5, PosY: tabH + logH, Width: divW, Height: float32(app.height) - tabH - logH - statusH,
			R: divCol[0], G: divCol[1], B: divCol[2], A: divCol[3],
		})
	}

	// 4. Cursor-following kubectl completion popup (FR-P1-03)
	if app.comp.visible && len(app.comp.candidates) > 0 {
		maxShow := len(app.comp.candidates)
		if maxShow > 8 {
			maxShow = 8
		}
		rowH := ch + 4*scale
		popW := 360.0 * scale
		popH := float32(maxShow)*rowH + 8*scale
		popX := padX + float32(snap.CursorCol)*cw
		popY := originY + float32(snap.CursorRow+1)*ch + 2*scale

		if popX+popW > float32(app.width)-padX {
			popX = float32(app.width) - padX - popW
		}
		if popX < padX {
			popX = padX
		}
		if popY+popH > float32(app.height)-statusH {
			popY = originY + float32(snap.CursorRow)*ch - popH - 2*scale
		}
		if popY < tabH+logH {
			popY = tabH + logH
		}

		rects = append(rects, RectInstance{
			PosX: popX, PosY: popY, Width: popW, Height: popH,
			R: 0.133, G: 0.153, B: 0.192, A: 0.96, CornerRadiusPx: 8 * scale,
		})
		for i := 0; i < maxShow; i++ {
			cand := app.comp.candidates[i]
			iy := popY + 4*scale + float32(i)*rowH
			if i == app.comp.selected {
				rects = append(rects, RectInstance{
					PosX: popX + 4*scale, PosY: iy, Width: popW - 8*scale, Height: rowH,
					R: 0.231, G: 0.427, B: 0.678, A: 0.9, CornerRadiusPx: 5 * scale,
				})
			}
			line := cand.Value
			if cand.Description != "" {
				line += "  " + cand.Description
			}
			glyphs = app.appendTextGlyphs(glyphs, truncateRunes(line, 40), popX+10*scale, iy+2*scale, defaultFG)
		}
	}

	// 5. Floating Search Bar at top-right (FR-P1-01)
	if app.search.visible {
		boxW := 400.0 * scale
		boxH := 34.0 * scale
		bx := float32(app.width) - boxW - 14*scale
		by := originY + 6*scale
		rects = append(rects, RectInstance{
			PosX: bx, PosY: by, Width: boxW, Height: boxH,
			R: 0.145, G: 0.172, B: 0.220, A: 0.97, CornerRadiusPx: 7 * scale,
		})
		countStr := "0/0"
		if app.search.errMsg != "" {
			countStr = app.search.errMsg
		} else if len(app.search.matches) > 0 {
			countStr = fmt.Sprintf("%d/%d", app.search.activeIdx+1, len(app.search.matches))
		}
		flags := ""
		if app.search.caseSensitive {
			flags += "[Aa]"
		}
		if app.search.useRegex {
			flags += "[.*]"
		}
		txt := fmt.Sprintf("Find: %s  (%s) %s", truncateRunes(app.search.query, 20), countStr, flags)
		glyphs = app.appendTextGlyphs(glyphs, txt, bx+10*scale, by+8*scale, defaultFG)
	}

	// 6. Inline Multi-Line Paste Confirmation Banner (FR-P0-04)
	if app.pasteConfirm.visible {
		bannerH := 56.0 * scale
		bx := padX
		by := originY + 6*scale
		bw := float32(app.width) - 2*padX
		rects = append(rects, RectInstance{
			PosX: bx, PosY: by, Width: bw, Height: bannerH,
			R: 0.220, G: 0.180, B: 0.090, A: 0.97, CornerRadiusPx: 8 * scale,
		})
		h1 := fmt.Sprintf("[多行粘贴确认: 共 %d 行] 按 Enter 确认粘贴，按 Esc 取消", app.pasteConfirm.lines)
		h2 := fmt.Sprintf("预览: %s | %s", app.pasteConfirm.preview1, app.pasteConfirm.preview2)
		glyphs = app.appendTextGlyphs(glyphs, h1, bx+12*scale, by+6*scale, [4]float32{1.0, 0.88, 0.55, 1.0})
		glyphs = app.appendTextGlyphs(glyphs, truncateRunes(h2, 90), bx+12*scale, by+28*scale, defaultFG)
	}

	// 7. Inline Production Dangerous Command Interception Banner (FR-P2-01)
	if app.prodConfirm.visible {
		bannerH := 42.0 * scale
		bx := padX
		by := originY + 6*scale
		bw := float32(app.width) - 2*padX
		rects = append(rects, RectInstance{
			PosX: bx, PosY: by, Width: bw, Height: bannerH,
			R: 0.450, G: 0.110, B: 0.110, A: 0.97, CornerRadiusPx: 8 * scale,
		})
		msg := fmt.Sprintf("[PROD 高危指令拦截] %s — 再按 Enter 确认执行，或按 Esc 取消", truncateRunes(app.prodConfirm.command, 55))
		glyphs = app.appendTextGlyphs(glyphs, msg, bx+12*scale, by+11*scale, [4]float32{1.0, 0.92, 0.92, 1.0})
	}

	// 8. Log Pod Target Input Prompt (FR-P1-04)
	if tab.logState.active && tab.logState.promptVisible {
		bannerH := 38.0 * scale
		bx := padX
		by := originY + 34*scale
		bw := 440.0 * scale
		rects = append(rects, RectInstance{
			PosX: bx, PosY: by, Width: bw, Height: bannerH,
			R: 0.145, G: 0.180, B: 0.240, A: 0.97, CornerRadiusPx: 7 * scale,
		})
		glyphs = app.appendTextGlyphs(glyphs, "Pod / Target: "+tab.logState.promptInput+"_", bx+12*scale, by+9*scale, defaultFG)
	}

	// 9. Session Exited Status Banner (FR-P2-02)
	statusY := float32(app.height) - statusH
	if tab.exited {
		bh := 30.0 * scale
		by := statusY - bh - 4*scale
		rects = append(rects, RectInstance{
			PosX: padX, PosY: by, Width: float32(app.width) - 2*padX, Height: bh,
			R: 0.350, G: 0.140, B: 0.140, A: 0.95, CornerRadiusPx: 6 * scale,
		})
		exitMsg := fmt.Sprintf("[会话已退出，Exit Code: %d — 按 Enter 重新启动，或按 Ctrl+Shift+Q 关闭窗格]", tab.exitCode)
		glyphs = app.appendTextGlyphs(glyphs, exitMsg, padX+10*scale, by+6*scale, [4]float32{1.0, 0.9, 0.9, 1.0})
	}

	// 9.4 v4.0 '+' Session Launcher Popup (FR-SES-03)
	if app.sessionPopupVisible {
		maxSes := len(app.sessionPopupItems)
		if maxSes > 8 {
			maxSes = 8
		}
		rowH := 26.0 * scale
		popW := 280.0 * scale
		popH := float32(maxSes+1)*rowH + 10*scale
		popX := 6*scale + float32(len(app.tabs))*(tabW+4*scale)
		if popX+popW > float32(app.width)-8*scale {
			popX = float32(app.width) - popW - 8*scale
		}
		popY := tabH + 4*scale
		rects = append(rects, RectInstance{
			PosX: popX, PosY: popY, Width: popW, Height: popH,
			R: 0.133, G: 0.153, B: 0.192, A: 0.98, CornerRadiusPx: 7 * scale,
		})
		for i := 0; i < maxSes; i++ {
			sp := app.sessionPopupItems[i]
			line := fmt.Sprintf("▶ %s (%s)", truncateRunes(sp.Name, 16), truncateRunes(sp.Namespace, 10))
			glyphs = app.appendTextGlyphs(glyphs, line, popX+10*scale, popY+6*scale+float32(i)*rowH, defaultFG)
		}
		localY := popY + 6*scale + float32(maxSes)*rowH
		glyphs = app.appendTextGlyphs(glyphs, "+ 打开本地空白 Shell", popX+10*scale, localY, app.theme.Accent)
	}

	// 9.5 Interactive Namespace Quick-Switch Popup (FR-UI-07)
	if app.nsPopupVisible && len(app.nsPopupItems) > 0 {
		maxShow := len(app.nsPopupItems)
		if maxShow > 8 {
			maxShow = 8
		}
		rowH := 24.0 * scale
		popW := 220.0 * scale
		popH := float32(maxShow)*rowH + 8*scale
		popX := 160.0 * scale
		popY := statusY - popH - 4*scale
		rects = append(rects, RectInstance{
			PosX: popX, PosY: popY, Width: popW, Height: popH,
			R: 0.133, G: 0.153, B: 0.192, A: 0.97, CornerRadiusPx: 7 * scale,
		})
		for i := 0; i < maxShow; i++ {
			glyphs = app.appendTextGlyphs(glyphs, "ns: "+truncateRunes(app.nsPopupItems[i], 22), popX+10*scale, popY+6*scale+float32(i)*rowH, defaultFG)
		}
	}

	// 9.8 Right-edge minimal vertical scrollbar (v5.0 Section 5.1(3))
	trackH := statusY - originY - 4*scale
	if trackH > 20*scale {
		sbX := float32(app.width) - 6*scale
		rects = append(rects, RectInstance{
			PosX: sbX, PosY: originY, Width: 4 * scale, Height: trackH,
			R: 0.14, G: 0.16, B: 0.20, A: 0.55, CornerRadiusPx: 2 * scale,
		})
		thumbH := trackH * 0.28
		if thumbH < 24*scale {
			thumbH = 24 * scale
		}
		thumbY := originY + trackH - thumbH
		if snap.ScrollOffset > 0 {
			ratio := float32(snap.ScrollOffset) / float32(snap.ScrollOffset+snap.Rows)
			thumbY = originY + (trackH-thumbH)*(1.0-ratio)
		}
		rects = append(rects, RectInstance{
			PosX: sbX, PosY: thumbY, Width: 4 * scale, Height: thumbH,
			R: 0.42, G: 0.48, B: 0.58, A: 0.85, CornerRadiusPx: 2 * scale,
		})
	}

	// 10. Bottom Status Bar — v5.0 4+2 Segments (Section 5.1(4) & TC-02)
	rects = append(rects, RectInstance{
		PosX: 0, PosY: statusY, Width: float32(app.width), Height: statusH,
		R: 0.082, G: 0.094, B: 0.118, A: 1.0,
	})

	app.kubeMu.RLock()
	ks := app.kubeStatus
	app.kubeMu.RUnlock()

	ctxName := tab.clusterContext
	if ctxName == "" {
		ctxName = ks.CurrentContext
	}
	nsName := tab.clusterNamespace
	if nsName == "" {
		nsName = ks.Namespace
	}
	if nsName == "" {
		nsName = "default"
	}
	kLabel := tab.kubectlVersion
	if kLabel == "" {
		kLabel = app.cfg.Settings.DefaultKubectl
	}
	if kLabel != "" && !strings.HasPrefix(kLabel, "v") && !strings.EqualFold(kLabel, "system") {
		kLabel = "v" + kLabel
	}

	sx := 10 * scale
	var leftStatus string
	if app.toastMsg != "" && time.Now().Before(app.toastUntil) {
		leftStatus = app.toastMsg
	} else if ctxName == "" {
		leftStatus = "Local Shell"
	} else {
		kPart := "K8S"
		if kLabel != "" && !strings.EqualFold(kLabel, "system") {
			kPart = "K8S " + kLabel
		}
		leftStatus = fmt.Sprintf("⎈ %s   ◎ %s   ⊞ %s", kPart, ctxName, nsName)
		if tab.clusterServer != "" {
			leftStatus += "   🌐 " + truncateRunes(tab.clusterServer, 36)
		}
	}
	glyphs = app.appendTextGlyphs(glyphs, leftStatus, sx, statusY+4*scale, [4]float32{0.580, 0.745, 0.965, 1.0})

	// Right 2 segments: Ln X, Col Y + UTF-8 (1-based cursor coordinates)
	rightStatus := fmt.Sprintf("Ln %d, Col %d   UTF-8", snap.CursorRow+1, snap.CursorCol+1)
	rightX := float32(app.width) - float32(len(rightStatus))*cw - 14*scale
	if rightX > sx+120*scale {
		glyphs = app.appendTextGlyphs(glyphs, rightStatus, rightX, statusY+4*scale, [4]float32{0.62, 0.67, 0.75, 1.0})
	}

	if err := app.renderer.RenderFrame(clearBG, rects, glyphs); err != nil {
		log.Printf("RenderFrame error: %v", err)
	}
}

func (app *appState) appendTextGlyphs(glyphs []GlyphInstance, text string, startX, startY float32, color [4]float32) []GlyphInstance {
	cw, _ := app.renderer.CellSize()
	x := startX
	for _, r := range text {
		if r == ' ' {
			x += cw
			continue
		}
		gm := app.atlas.Lookup(r)
		if !gm.Empty {
			glyphs = append(glyphs, GlyphInstance{
				PosX:   x + gm.OffsetX,
				PosY:   startY + gm.OffsetY,
				Width:  gm.Width,
				Height: gm.Height,
				U0:     gm.U0, V0: gm.V0,
				U1:     gm.U1, V1: gm.V1,
				R:      color[0], G: color[1], B: color[2], A: color[3],
			})
		}
		if r > 0x00FF {
			x += cw * 2
		} else {
			x += cw
		}
	}
	return glyphs
}

func truncateRunes(s string, maxLen int) string {
	rs := []rune(s)
	if len(rs) <= maxLen {
		return s
	}
	if maxLen <= 1 {
		return string(rs[:maxLen])
	}
	return string(rs[:maxLen-1]) + "…"
}

func maxInt32(a, b int32) int32 {
	if a > b {
		return a
	}
	return b
}

func maxInt(a, b int) int {
	if a > b {
		return a
	}
	return b
}
