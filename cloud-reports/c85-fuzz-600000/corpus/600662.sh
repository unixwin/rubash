x=by
for i in 1 2 3; do
  if (( i > 1 )); then continue; fi
  (
    set -m
    (
      v=$(
        [[ $x = a* ]] && {
          x+=z
          printf '%s\0' "26:$?:$x"
          false
        } || echo "fallback:$?"
      )
      echo "sub:$?:$v"
      exit 3
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
  x+=a
done
