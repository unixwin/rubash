x=a
trap 'echo "DEBUG:$?:$x"' DEBUG
v=$(
  (
    set -m
    (
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          printf '%s ' "91:$x:$i:$j" >&2
          echo "err:$x" >&2
          if (( i == 2 )); then continue 2; fi
          x+=a
        done
      done
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
trap - DEBUG
echo "end:$?:$x"
