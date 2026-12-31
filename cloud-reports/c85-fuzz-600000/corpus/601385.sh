x=a
(
  set -m
  (
    v=$(
      [[ $x = a* ]] && {
        (( n+=1 ))
        printf '%s\0' "2:$x:$i:$j"
        false
      } || echo "fallback:$?"
    )
    echo "sub:$?:$v"
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
