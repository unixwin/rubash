x=by
trap 'echo "DEBUG:$?:$x"' DEBUG
v=$(
  ! false && {
    printf '%s\0' "77:$x:$1:$#"
    echo "err:$x" >&2
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
trap - DEBUG
