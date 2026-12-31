x=b
for i in 1 2 3; do
  if (( i == 2 )); then continue; fi
  (( $# == 0 )) && {
    (
      set -m
      (
        trap 'echo "EXIT:$?:$x"' EXIT
        (( n+=1 ))
        printf '<%s>\n' "79:$x:$v"
        false
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } || echo "fallback:$?"
  echo "iter:$?:$i"
done
