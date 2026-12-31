x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    v=$(
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      printf '<%s>\n' "36:$x:$v" >&2
      echo "err:$x" >&2
      trap - DEBUG
    )
    echo "sub:$?:$v"
    return "$?"
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer a b
