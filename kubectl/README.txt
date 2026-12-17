KubeTerm v3.1 Offline kubectl Probe Directory
=============================================

Drop one or more offline kubectl binaries into this directory. KubeTerm scans
both layouts automatically (depth <= 2):

1. Version subdirectories:
   kubectl\1.28.15\kubectl.exe
   kubectl\1.31.2\kubectl.exe

2. Flat executables:
   kubectl\kubectl-1.28.exe
   kubectl\kubectl-v1.31.2.exe

Open Settings (Ctrl+,) -> "kubectl 探测目录" to scan, import a single binary,
or bind a specific kubectl version globally or per cluster.
