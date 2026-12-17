//go:build windows

package ui

import (
	"unicode/utf16"
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	cfUnicodeText = 13
	gmemMoveable  = 0x0002
)

var (
	user32Clip          = windows.NewLazySystemDLL("user32.dll")
	kernel32Clip        = windows.NewLazySystemDLL("kernel32.dll")
	procOpenClipboard   = user32Clip.NewProc("OpenClipboard")
	procCloseClipboard  = user32Clip.NewProc("CloseClipboard")
	procEmptyClipboard  = user32Clip.NewProc("EmptyClipboard")
	procGetClipboard    = user32Clip.NewProc("GetClipboardData")
	procSetClipboard    = user32Clip.NewProc("SetClipboardData")
	procGlobalAlloc     = kernel32Clip.NewProc("GlobalAlloc")
	procGlobalLock      = kernel32Clip.NewProc("GlobalLock")
	procGlobalUnlock    = kernel32Clip.NewProc("GlobalUnlock")
	procGlobalFree      = kernel32Clip.NewProc("GlobalFree")
	procGlobalSize      = kernel32Clip.NewProc("GlobalSize")
)

func setClipboardText(hwnd uintptr, text string) error {
	r1, _, err := procOpenClipboard.Call(hwnd)
	if r1 == 0 {
		return err
	}
	defer procCloseClipboard.Call()
	procEmptyClipboard.Call()

	u16 := utf16.Encode([]rune(text))
	u16 = append(u16, 0)
	byteLen := uintptr(len(u16) * 2)

	hMem, _, err := procGlobalAlloc.Call(gmemMoveable, byteLen)
	if hMem == 0 {
		return err
	}
	ptr, _, err := procGlobalLock.Call(hMem)
	if ptr == 0 {
		procGlobalFree.Call(hMem)
		return err
	}
	dst := unsafe.Slice((*uint16)(unsafe.Pointer(ptr)), len(u16))
	copy(dst, u16)
	procGlobalUnlock.Call(hMem)

	r1, _, err = procSetClipboard.Call(cfUnicodeText, hMem)
	if r1 == 0 {
		procGlobalFree.Call(hMem)
		return err
	}
	return nil
}

func getClipboardText(hwnd uintptr) string {
	r1, _, _ := procOpenClipboard.Call(hwnd)
	if r1 == 0 {
		return ""
	}
	defer procCloseClipboard.Call()

	hData, _, _ := procGetClipboard.Call(cfUnicodeText)
	if hData == 0 {
		return ""
	}
	ptr, _, _ := procGlobalLock.Call(hData)
	if ptr == 0 {
		return ""
	}
	defer procGlobalUnlock.Call(hData)

	sizeBytes, _, _ := procGlobalSize.Call(hData)
	maxUnits := int(sizeBytes / 2)
	if maxUnits <= 0 {
		return ""
	}
	raw := unsafe.Slice((*uint16)(unsafe.Pointer(ptr)), maxUnits)
	end := 0
	for end < len(raw) && raw[end] != 0 {
		end++
	}
	return string(utf16.Decode(raw[:end]))
}
