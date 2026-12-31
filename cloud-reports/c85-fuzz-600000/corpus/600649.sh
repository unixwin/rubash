x=ab
{
  v=$(
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    printf '%s\0' "97:$x"
    false
    trap - ERR
  )
  echo "sub:$?:$v"
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
