x=ax
(
  (
    {
      read -r v
      v=$(
        trap 'echo "RETURN:$?:$x"' RETURN
        printf '%s\n' "21:$x:$v"
        false
        trap - RETURN
      )
      echo "sub:$?:$v"
    } 2>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 0
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
