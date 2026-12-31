x=by
(
  set -m
  (
    {
      trap 'echo "EXIT:$?:$x"' EXIT
      i=0
      while (( i < 3 )); do
        (( ++i ))
        x+=z
        printf '%s ' "54:$x:$i:$j"
        [[ $x = a* ]]
        if (( i == 2 )); then continue; fi
        x+=a
      done
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
