x=a
(
  set -m
  (
    {
      read -r v
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      for i in 1 2 3; do
        for j in a b; do
          if (( i > 1 )); then continue 2; fi
          printf '%s\n' "93:$?:$x"
          [[ $x = a* ]]
          echo "iter:$?:$i"
        done
      done
      trap - DEBUG
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
