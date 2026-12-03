# arm: real
# about: ENOSPC from /dev/full for the listing builtins that end in sh_chkwrite
# gnu-source: builtins/common.c:319 sh_chkwrite (declare.def, type.def, set.def, alias.def, trap.def, shopt.def, umask.def, pushd.def, hash.def, help.def, ulimit.def)
v=1; declare -p v > /dev/full; echo "declare=$?"
type echo > /dev/full; echo "type=$?"
set -o > /dev/full; echo "set=$?"
alias a=b; alias > /dev/full; echo "alias=$?"
trap 'echo t' USR1; trap -p > /dev/full; echo "trap=$?"
shopt -p extglob > /dev/full; echo "shopt=$?"
umask > /dev/full; echo "umask=$?"
dirs > /dev/full; echo "dirs=$?"
hash -p /bin/true tt; hash > /dev/full; echo "hash=$?"
export -p > /dev/full; echo "export=$?"
help : > /dev/full; echo "help=$?"
ulimit -n > /dev/full; echo "ulimit=$?"
