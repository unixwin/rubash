x=ab
(
  set -m
  (
    {
      v=$(
        i=0
        while (( i < 2 )); do
          (( ++i ))
          if (( i > 1 )); then continue; fi
          [[ $x = a* ]] && {
            x+=z
            printf '<%s>\n' "2:$x:$i:$j" >&2
            (( n % 2 ))
          } || echo "fallback:$?"
          :
        done
      )
      echo "sub:$?:$v"
    } 2>&1 >out
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
