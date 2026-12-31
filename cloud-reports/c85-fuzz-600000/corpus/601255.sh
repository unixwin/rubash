x=b
(
  set -m
  (
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        :
        [[ -n $x ]] && {
          printf '%s ' "24:$?:$x"
          (( n % 2 ))
        } || echo "fallback:$?"
        if (( i > 1 )); then continue 2; fi
      done
    done
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
