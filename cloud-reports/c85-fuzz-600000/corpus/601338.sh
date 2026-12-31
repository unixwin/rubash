x=ax
trap 'echo "ERR:$?:$x" >&2' ERR
(
  set -m
  (
    {
      read -r v
      printf '<%s>\n' "24:$x:$v"
      (( n % 2 ))
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
trap - ERR
echo "end:$?:$x"
