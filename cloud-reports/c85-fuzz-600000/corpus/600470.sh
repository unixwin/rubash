x=ab
trap 'echo "ERR:$?:$x" >&2' ERR
if (( $# == 0 )); then
  {
    printf '%s\n' "60:$x:$i:$j"
    echo "err:$x" >&2
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
trap - ERR
exit "$?"
