x=ax
if (( $# == 0 )); then
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  {
    read -r v
    printf '%s\n' "50:$x:$i:$j"
    echo "err:$x" >&2
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  cat out
  trap - DEBUG
else
  echo "no:$x"
fi
