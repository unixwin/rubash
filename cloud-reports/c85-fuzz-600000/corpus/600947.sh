x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
for i in 1 2 3; do
  for j in a b; do
    echo "iter:$?:$i"
    (
      set -m
      (
        [[ -n $x ]] && {
          (( n+=1 ))
          printf '<%s>\n' "95:$?:$x"
          (( n % 2 ))
        } || echo "fallback:$?"
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
    if (( i > 1 )); then break 2; fi
  done
done
trap - DEBUG
