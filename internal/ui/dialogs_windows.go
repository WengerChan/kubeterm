//go:build windows

package ui

import (
	"os"
	"strings"
	"unicode/utf16"
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	wmDropFiles        = 0x0233
	ofnFileMustExist   = 0x00001000
	ofnPathMustExist   = 0x00000800
	ofnNoChangeDir     = 0x00000008
	ofnExplorer        = 0x00080000
	swShowNormal       = 1
	bifReturnOnlyFSDir = 0x00000001
	bifNewDialogStyle  = 0x00000040
)

var (
	comdlg32DLL              = windows.NewLazySystemDLL("comdlg32.dll")
	shell32DLL               = windows.NewLazySystemDLL("shell32.dll")
	ole32DLL                 = windows.NewLazySystemDLL("ole32.dll")
	procGetOpenFileName      = comdlg32DLL.NewProc("GetOpenFileNameW")
	procShellExecuteW        = shell32DLL.NewProc("ShellExecuteW")
	procDragAcceptFiles      = shell32DLL.NewProc("DragAcceptFiles")
	procDragQueryFileW       = shell32DLL.NewProc("DragQueryFileW")
	procDragFinish           = shell32DLL.NewProc("DragFinish")
	procSHBrowseForFolderW   = shell32DLL.NewProc("SHBrowseForFolderW")
	procSHGetPathFromIDListW = shell32DLL.NewProc("SHGetPathFromIDListW")
	procCoTaskMemFree        = ole32DLL.NewProc("CoTaskMemFree")
)

type openFileNameW struct {
	LStructSize       uint32
	HwndOwner         uintptr
	HInstance         uintptr
	LpstrFilter       *uint16
	LpstrCustomFilter *uint16
	NMaxCustFilter    uint32
	NFilterIndex      uint32
	LpstrFile         *uint16
	NMaxFile          uint32
	LpstrFileTitle    *uint16
	NMaxFileTitle     uint32
	LpstrInitialDir   *uint16
	LpstrTitle        *uint16
	Flags             uint32
	NFileOffset       uint16
	NFileExtension    uint16
	LpstrDefExt       *uint16
	LCustData         uintptr
	LpfnHook          uintptr
	LpTemplateName    *uint16
	PvReserved        unsafe.Pointer
	DwReserved        uint32
	FlagsEx           uint32
}

type browseInfoW struct {
	HwndOwner      uintptr
	PidlRoot       uintptr
	PszDisplayName *uint16
	LpszTitle      *uint16
	UlFlags        uint32
	Lpfn           uintptr
	LParam         uintptr
	IImage         int32
}

// openFileDialog opens the native Windows file picker via comdlg32.dll (zero CGO).
func openFileDialog(hwnd uintptr, title string, filterPairs []string) (string, bool) {
	var filterBuf []uint16
	for _, s := range filterPairs {
		filterBuf = append(filterBuf, utf16.Encode([]rune(s))...)
		filterBuf = append(filterBuf, 0)
	}
	filterBuf = append(filterBuf, 0)

	fileBuf := make([]uint16, 4096)
	titlePtr, _ := windows.UTF16PtrFromString(title)

	ofn := openFileNameW{
		LStructSize: uint32(unsafe.Sizeof(openFileNameW{})),
		HwndOwner:   hwnd,
		LpstrFile:   &fileBuf[0],
		NMaxFile:    uint32(len(fileBuf)),
		LpstrTitle:  titlePtr,
		Flags:       ofnFileMustExist | ofnPathMustExist | ofnNoChangeDir | ofnExplorer,
	}
	if len(filterBuf) > 1 {
		ofn.LpstrFilter = &filterBuf[0]
		ofn.NFilterIndex = 1
	}

	r, _, _ := procGetOpenFileName.Call(uintptr(unsafe.Pointer(&ofn)))
	if r == 0 {
		return "", false
	}
	return windows.UTF16ToString(fileBuf), true
}

// selectFolderDialog opens the native Windows folder picker via shell32.dll (zero CGO; FR-SES-01 / FR-KUB-01).
func selectFolderDialog(hwnd uintptr, title string) (string, bool) {
	dispBuf := make([]uint16, 260)
	titlePtr, _ := windows.UTF16PtrFromString(title)
	bi := browseInfoW{
		HwndOwner:      hwnd,
		PszDisplayName: &dispBuf[0],
		LpszTitle:      titlePtr,
		UlFlags:        bifReturnOnlyFSDir | bifNewDialogStyle,
	}
	pidl, _, _ := procSHBrowseForFolderW.Call(uintptr(unsafe.Pointer(&bi)))
	if pidl == 0 {
		return "", false
	}
	defer procCoTaskMemFree.Call(pidl)

	pathBuf := make([]uint16, 4096)
	ok, _, _ := procSHGetPathFromIDListW.Call(pidl, uintptr(unsafe.Pointer(&pathBuf[0])))
	if ok == 0 {
		return "", false
	}
	return windows.UTF16ToString(pathBuf), true
}

// openFolderInExplorer ensures dir exists and opens it in Windows Explorer via ShellExecuteW.
func openFolderInExplorer(dir string) error {
	dir = strings.TrimSpace(dir)
	if dir == "" {
		return nil
	}
	_ = os.MkdirAll(dir, 0o755)
	verb, _ := windows.UTF16PtrFromString("open")
	pathPtr, _ := windows.UTF16PtrFromString(dir)
	procShellExecuteW.Call(0, uintptr(unsafe.Pointer(verb)), uintptr(unsafe.Pointer(pathPtr)), 0, 0, swShowNormal)
	return nil
}

// enableFileDrop registers hwnd to accept WM_DROPFILES from Windows Explorer.
func enableFileDrop(hwnd uintptr) {
	procDragAcceptFiles.Call(hwnd, 1)
}

// queryDroppedFile returns the first dropped file path from an HDROP handle and releases the handle.
func queryDroppedFile(hDrop uintptr) string {
	defer procDragFinish.Call(hDrop)
	count, _, _ := procDragQueryFileW.Call(hDrop, 0xFFFFFFFF, 0, 0)
	if count == 0 {
		return ""
	}
	buf := make([]uint16, 4096)
	n, _, _ := procDragQueryFileW.Call(hDrop, 0, uintptr(unsafe.Pointer(&buf[0])), uintptr(len(buf)))
	if n == 0 {
		return ""
	}
	return windows.UTF16ToString(buf[:n])
}
