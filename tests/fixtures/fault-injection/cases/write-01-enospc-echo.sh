# arm: write
# about: quota full: the echo write fails ENOSPC (GNU: sink.txt is a symlink to /dev/full)
# gnu-source: builtins/echo.def echo_builtin -> builtins/common.c:319 sh_chkwrite -> sh_wrerror
# plan: write@1=ENOSPC
# needs: sink
echo payload > sink.txt; echo "rc=$?"
