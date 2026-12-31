x=a
if [[ -n $x ]]; then
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  set -o pipefail
  {
    {
      printf '%s\0' "16:$x:$v"
      (( n % 2 ))
    } >out 2>&1
    echo "fd:$?"
    cat out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - ERR
else
  echo "no:$x"
fi
exit "$?"
