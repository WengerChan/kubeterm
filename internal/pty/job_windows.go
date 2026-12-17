//go:build windows

package pty

import (
	"fmt"
	"unsafe"

	"golang.org/x/sys/windows"
)

// JobObject 绑定到当前会话，确保宿主关闭或崩溃时内核自动清理所有派生子进程。
type JobObject struct {
	handle windows.Handle
}

func NewKillOnCloseJob() (*JobObject, error) {
	h, err := windows.CreateJobObject(nil, nil)
	if err != nil {
		return nil, fmt.Errorf("CreateJobObject failed: %w", err)
	}

	var info windows.JOBOBJECT_EXTENDED_LIMIT_INFORMATION
	info.BasicLimitInformation.LimitFlags = windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE

	_, err = windows.SetInformationJobObject(
		h,
		windows.JobObjectExtendedLimitInformation,
		uintptr(unsafe.Pointer(&info)),
		uint32(unsafe.Sizeof(info)),
	)
	if err != nil {
		_ = windows.CloseHandle(h)
		return nil, fmt.Errorf("SetInformationJobObject failed: %w", err)
	}

	return &JobObject{handle: h}, nil
}

func (j *JobObject) AssignProcess(procHandle windows.Handle) error {
	if j == nil || j.handle == 0 {
		return nil
	}
	return windows.AssignProcessToJobObject(j.handle, procHandle)
}

func (j *JobObject) Close() error {
	if j == nil || j.handle == 0 {
		return nil
	}
	err := windows.CloseHandle(j.handle)
	j.handle = 0
	return err
}
