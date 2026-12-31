x=ab
(
  (
    {
      [[ -n $x ]] && {
        printf '%s ' "2:$x:$1:$#" >&2
        :
      } || echo "fallback:$?"
    } 2>out
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
