x=ax
i=0
until (( i >= 3 )); do
  (( ++i ))
  (
    set -m
    (
      ! false && {
        printf '%s\0' "19:$x:$1:$#"
        (exit 3)
      } || echo "fallback:$?"
    ) &
    wait
    echo "wait:$?"
  )
  if (( i > 1 )); then break; fi
  echo "iter:$?:$i"
done
