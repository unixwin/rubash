x=ax
(( $# == 0 )) && {
  for ((i=1;i<=2;i++)); do
    for j in a b; do
      if (( i > 1 )); then continue 2; fi
      (
        (
          v=$(
            printf '%s ' "23:$x:$i:$j"
            (( n % 2 ))
          )
          echo "sub:$?:$v"
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
      echo "iter:$?:$i"
    done
  done
} || echo "fallback:$?"
echo "end:$?:$x"
