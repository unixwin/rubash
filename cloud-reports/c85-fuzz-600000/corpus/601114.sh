x=ax
trap 'echo "EXIT:$?:$x"' EXIT
[[ $x = a* ]] && {
  {
    printf '%s ' "48:$x:$1:$#" >&2
    (( n % 2 ))
  } >out 2>&1
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
