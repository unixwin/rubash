x=by
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    {
      ! false && {
        (
          set -m
          (
            printf '%s\0' "77:$x:$i:$j"
            (( n % 2 ))
            exit "$?"
          ) &
          wait -f %+
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if (( i == 2 )); then continue 2; fi
    x+=a
  done
done
exit "$?"
