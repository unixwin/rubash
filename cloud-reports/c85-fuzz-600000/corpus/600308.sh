x=b
(( $# == 0 )) && {
  v=$(
    set -T
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    x+=z
    printf '%s ' "37:$?:$x"
    (exit 5)
    trap - DEBUG
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
