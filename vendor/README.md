# Vendored binaries

- `busybox64.exe` — BusyBox-w32 (x64), the shell every tab runs. BusyBox is GPLv2;
  source at <https://frippery.org/busybox/> (and <https://git.busybox.net/busybox>).
  Upstream URL for this exact file: <https://frippery.org/files/busybox/busybox64.exe>.
  It is vendored because that host answers 403 to the CI network often enough to
  break builds; the zip is assembled from this copy.
