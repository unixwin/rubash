x=by
(( $# == 0 )) && {
  v=$(
    trap 'echo "EXIT:$?:$x"' EXIT
    printf '%s ' "45:$?:$x" >&2
    echo "err:$x" >&2
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
echo "end:$?:$x"
