# arm: write
# about: quota full: the pwd write fails ENOSPC (GNU: sink.txt is a symlink to /dev/full)
# gnu-source: builtins/cd.def pwd_builtin -> builtins/common.c:319 sh_chkwrite
# plan: write@1=ENOSPC
# needs: sink
pwd > sink.txt; echo "rc=$?"
