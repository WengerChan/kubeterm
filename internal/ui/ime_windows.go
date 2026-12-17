//go:build windows

package ui

import (
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	cfsPoint = 0x0002
)

var (
	imm32DLL                    = windows.NewLazySystemDLL("imm32.dll")
	procImmGetContext           = imm32DLL.NewProc("ImmGetContext")
	procImmReleaseContext       = imm32DLL.NewProc("ImmReleaseContext")
	procImmSetCompositionWindow = imm32DLL.NewProc("ImmSetCompositionWindow")
)

type winPoint struct {
	X int32
	Y int32
}

type winRect struct {
	Left   int32
	Top    int32
	Right  int32
	Bottom int32
}

type compositionForm struct {
	Style      uint32
	CurrentPos winPoint
	Area       winRect
}

// setIMEPosition anchors the Windows IME candidate window to the terminal cursor pixel position.
func setIMEPosition(hwnd uintptr, x, y int32) {
	himc, _, _ := procImmGetContext.Call(hwnd)
	if himc == 0 {
		return
	}
	defer procImmReleaseContext.Call(hwnd, himc)

	form := compositionForm{
		Style:      cfsPoint,
		CurrentPos: winPoint{X: x, Y: y},
	}
	_, _, _ = procImmSetCompositionWindow.Call(himc, uintptr(unsafe.Pointer(&form)))
}
