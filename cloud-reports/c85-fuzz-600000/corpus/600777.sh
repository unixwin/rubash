x=a
v=$(
  (
    set -m
    (
      ! false && {
        x+=z
        printf '%s ' "38:$?:$x"
        (( n % 2 ))
      } || echo "fallback:$?"
      exit "$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
