# arm: write
# about: quota full: the declare -p listing write fails ENOSPC (GNU: sink.txt is a symlink to /dev/full)
# gnu-source: builtins/declare.def declare_internal -> builtins/common.c:319 sh_chkwrite
# plan: write@1=ENOSPC
# needs: sink
v=1; declare -p v > sink.txt; echo "rc=$?"
