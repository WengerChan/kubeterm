//go:build windows

package pty

import (
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"syscall"
	"unicode/utf16"
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	procThreadAttributePseudoConsole = 0x00020016
	extendedStartupInfoPresent       = 0x00080000
	createUnicodeEnvironment         = 0x00000400
)

type conptyAPI struct {
	createPseudoConsole *windows.LazyProc
	resizePseudoConsole *windows.LazyProc
	closePseudoConsole  *windows.LazyProc
	bundled             bool
}

var (
	kernel32DLL                 = windows.NewLazySystemDLL("kernel32.dll")
	procUpdateProcThreadAttr    = kernel32DLL.NewProc("UpdateProcThreadAttribute")
	procInitializeProcThreadLst = kernel32DLL.NewProc("InitializeProcThreadAttributeList")
	procDeleteProcThreadLst     = kernel32DLL.NewProc("DeleteProcThreadAttributeList")
)

func loadConPTYAPI(conptyDir string) (*conptyAPI, error) {
	if conptyDir != "" {
		dllPath := filepath.Join(conptyDir, "conpty.dll")
		if _, err := os.Stat(dllPath); err == nil {
			dll := windows.NewLazyDLL(dllPath)
			if err := dll.Load(); err == nil {
				return &conptyAPI{
					createPseudoConsole: dll.NewProc("CreatePseudoConsole"),
					resizePseudoConsole: dll.NewProc("ResizePseudoConsole"),
					closePseudoConsole:  dll.NewProc("ClosePseudoConsole"),
					bundled:             true,
				}, nil
			}
		}
	}

	api := &conptyAPI{
		createPseudoConsole: kernel32DLL.NewProc("CreatePseudoConsole"),
		resizePseudoConsole: kernel32DLL.NewProc("ResizePseudoConsole"),
		closePseudoConsole:  kernel32DLL.NewProc("ClosePseudoConsole"),
	}
	if err := api.createPseudoConsole.Find(); err != nil {
		return nil, fmt.Errorf("system does not support ConPTY (requires Windows 10 1903+): %w", err)
	}
	return api, nil
}

func packCoord(cols, rows uint16) uintptr {
	return uintptr(uint32(cols) | (uint32(rows) << 16))
}

type SessionConfig struct {
	ShellPath string
	Args      []string
	WorkDir   string
	Cols      uint16
	Rows      uint16
	Env       map[string]string
	ConPTYDir string
}

type ConPTYSession struct {
	api       *conptyAPI
	hpc       windows.Handle
	inWrite   *os.File
	outRead   *os.File
	procInfo  windows.ProcessInformation
	job       *JobObject
	closeOnce sync.Once
}

func StartSession(cfg SessionConfig) (*ConPTYSession, error) {
	if cfg.ShellPath == "" {
		return nil, errors.New("ShellPath is required (must point to busybox64u.exe)")
	}
	if _, err := os.Stat(cfg.ShellPath); err != nil {
		return nil, fmt.Errorf("shell executable not found at %s: %w", cfg.ShellPath, err)
	}
	if cfg.Cols == 0 {
		cfg.Cols = 120
	}
	if cfg.Rows == 0 {
		cfg.Rows = 36
	}

	api, err := loadConPTYAPI(cfg.ConPTYDir)
	if err != nil {
		return nil, err
	}

	var inRead, inWrite, outRead, outWrite windows.Handle
	if err := windows.CreatePipe(&inRead, &inWrite, nil, 0); err != nil {
		return nil, fmt.Errorf("CreatePipe(in) failed: %w", err)
	}
	if err := windows.CreatePipe(&outRead, &outWrite, nil, 0); err != nil {
		_ = windows.CloseHandle(inRead)
		_ = windows.CloseHandle(inWrite)
		return nil, fmt.Errorf("CreatePipe(out) failed: %w", err)
	}

	var hpc windows.Handle
	r1, _, _ := api.createPseudoConsole.Call(
		packCoord(cfg.Cols, cfg.Rows),
		uintptr(inRead),
		uintptr(outWrite),
		0,
		uintptr(unsafe.Pointer(&hpc)),
	)
	_ = windows.CloseHandle(inRead)
	_ = windows.CloseHandle(outWrite)
	if r1 != 0 {
		_ = windows.CloseHandle(inWrite)
		_ = windows.CloseHandle(outRead)
		return nil, fmt.Errorf("CreatePseudoConsole HRESULT=0x%x", r1)
	}

	cleanupConPTY := func() {
		api.closePseudoConsole.Call(uintptr(hpc))
		_ = windows.CloseHandle(inWrite)
		_ = windows.CloseHandle(outRead)
	}

	attrListBuf, err := newPseudoConsoleAttrList(hpc)
	if err != nil {
		cleanupConPTY()
		return nil, err
	}
	defer procDeleteProcThreadLst.Call(uintptr(unsafe.Pointer(&attrListBuf[0])))

	siEx := windows.StartupInfoEx{
		StartupInfo: windows.StartupInfo{
			Cb: uint32(unsafe.Sizeof(windows.StartupInfoEx{})),
		},
		ProcThreadAttributeList: (*windows.ProcThreadAttributeList)(unsafe.Pointer(&attrListBuf[0])),
	}

	cmdLine := buildCommandLine(cfg.ShellPath, cfg.Args)
	cmdLinePtr, err := windows.UTF16PtrFromString(cmdLine)
	if err != nil {
		cleanupConPTY()
		return nil, err
	}

	var workDirPtr *uint16
	if cfg.WorkDir != "" {
		workDirPtr, err = windows.UTF16PtrFromString(cfg.WorkDir)
		if err != nil {
			cleanupConPTY()
			return nil, err
		}
	}

	envBlock := buildUnicodeEnvBlock(cfg.Env)
	var envPtr *uint16
	if len(envBlock) > 0 {
		envPtr = &envBlock[0]
	}

	job, err := NewKillOnCloseJob()
	if err != nil {
		cleanupConPTY()
		return nil, err
	}

	var pi windows.ProcessInformation
	flags := uint32(extendedStartupInfoPresent | createUnicodeEnvironment | windows.CREATE_SUSPENDED)
	err = windows.CreateProcess(
		nil, cmdLinePtr, nil, nil, false, flags, envPtr, workDirPtr, &siEx.StartupInfo, &pi,
	)
	if err != nil {
		_ = job.Close()
		cleanupConPTY()
		return nil, fmt.Errorf("CreateProcess(%s) failed: %w", cmdLine, err)
	}

	if err := job.AssignProcess(pi.Process); err != nil {
		_ = windows.TerminateProcess(pi.Process, 1)
		_ = windows.CloseHandle(pi.Thread)
		_ = windows.CloseHandle(pi.Process)
		_ = job.Close()
		cleanupConPTY()
		return nil, fmt.Errorf("AssignProcessToJobObject failed: %w", err)
	}
	if _, err := windows.ResumeThread(pi.Thread); err != nil {
		_ = windows.TerminateProcess(pi.Process, 1)
		_ = windows.CloseHandle(pi.Thread)
		_ = windows.CloseHandle(pi.Process)
		_ = job.Close()
		cleanupConPTY()
		return nil, fmt.Errorf("ResumeThread failed: %w", err)
	}

	return &ConPTYSession{
		api:      api,
		hpc:      hpc,
		inWrite:  os.NewFile(uintptr(inWrite), "conpty-in"),
		outRead:  os.NewFile(uintptr(outRead), "conpty-out"),
		procInfo: pi,
		job:      job,
	}, nil
}

func (s *ConPTYSession) Read(p []byte) (int, error)  { return s.outRead.Read(p) }
func (s *ConPTYSession) Write(p []byte) (int, error) { return s.inWrite.Write(p) }
func (s *ConPTYSession) PID() uint32                 { return s.procInfo.ProcessId }
func (s *ConPTYSession) UsingBundledConPTY() bool    { return s.api != nil && s.api.bundled }

func (s *ConPTYSession) Resize(cols, rows uint16) error {
	if cols == 0 || rows == 0 {
		return errors.New("invalid terminal dimensions")
	}
	r1, _, _ := s.api.resizePseudoConsole.Call(uintptr(s.hpc), packCoord(cols, rows))
	if r1 != 0 {
		return fmt.Errorf("ResizePseudoConsole HRESULT=0x%x", r1)
	}
	return nil
}

func (s *ConPTYSession) Wait() (int, error) {
	_, err := windows.WaitForSingleObject(s.procInfo.Process, windows.INFINITE)
	if err != nil {
		return -1, err
	}
	var exitCode uint32
	if err := windows.GetExitCodeProcess(s.procInfo.Process, &exitCode); err != nil {
		return -1, err
	}
	return int(exitCode), nil
}

func (s *ConPTYSession) Close() error {
	s.closeOnce.Do(func() {
		_ = s.job.Close()
		if s.hpc != 0 {
			s.api.closePseudoConsole.Call(uintptr(s.hpc))
			s.hpc = 0
		}
		_ = s.inWrite.Close()
		_ = s.outRead.Close()
		_ = windows.CloseHandle(s.procInfo.Thread)
		_ = windows.CloseHandle(s.procInfo.Process)
	})
	return nil
}

func newPseudoConsoleAttrList(hpc windows.Handle) ([]byte, error) {
	var size uintptr
	procInitializeProcThreadLst.Call(0, 1, 0, uintptr(unsafe.Pointer(&size)))
	if size == 0 {
		return nil, errors.New("InitializeProcThreadAttributeList returned zero size")
	}
	buf := make([]byte, size)
	r1, _, err := procInitializeProcThreadLst.Call(
		uintptr(unsafe.Pointer(&buf[0])), 1, 0, uintptr(unsafe.Pointer(&size)),
	)
	if r1 == 0 {
		return nil, fmt.Errorf("InitializeProcThreadAttributeList failed: %w", err)
	}
	r1, _, err = procUpdateProcThreadAttr.Call(
		uintptr(unsafe.Pointer(&buf[0])), 0, procThreadAttributePseudoConsole,
		uintptr(hpc), unsafe.Sizeof(hpc), 0, 0,
	)
	if r1 == 0 {
		procDeleteProcThreadLst.Call(uintptr(unsafe.Pointer(&buf[0])))
		return nil, fmt.Errorf("UpdateProcThreadAttribute failed: %w", err)
	}
	return buf, nil
}

func buildCommandLine(exe string, args []string) string {
	parts := make([]string, 0, 1+len(args))
	parts = append(parts, syscall.EscapeArg(exe))
	for _, a := range args {
		parts = append(parts, syscall.EscapeArg(a))
	}
	return strings.Join(parts, " ")
}

func buildUnicodeEnvBlock(overrides map[string]string) []uint16 {
	merged := make(map[string]string)
	for _, kv := range os.Environ() {
		if k, v, ok := strings.Cut(kv, "="); ok {
			merged[strings.ToUpper(k)] = k + "=" + v
		}
	}
	for k, v := range overrides {
		merged[strings.ToUpper(k)] = k + "=" + v
	}
	keys := make([]string, 0, len(merged))
	for k := range merged {
		keys = append(keys, k)
	}
	sort.Strings(keys)

	var block []uint16
	for _, k := range keys {
		block = append(block, utf16.Encode([]rune(merged[k]))...)
		block = append(block, 0)
	}
	block = append(block, 0)
	return block
}

var _ io.ReadWriteCloser = (*ConPTYSession)(nil)
