# arm: real
# about: ENOSPC from /dev/full through sh_chkwrite for the core output builtins
# gnu-source: builtins/common.c:319 sh_chkwrite -> sh_wrerror ("write error: %s")
echo payload > /dev/full; echo "echo=$?"
printf '%s\n' payload > /dev/full; echo "printf=$?"
pwd > /dev/full; echo "pwd=$?"
echo payload >> /dev/full; echo "append=$?"
