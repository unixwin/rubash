# arm: write
# about: quota full: the printf write fails ENOSPC (GNU: sink.txt is a symlink to /dev/full)
# gnu-source: builtins/printf.def printf_builtin (PRETURN -> sh_chkwrite) -> builtins/common.c:319 sh_wrerror
# plan: write@1=ENOSPC
# needs: sink
printf '%s\n' payload > sink.txt; echo "rc=$?"
