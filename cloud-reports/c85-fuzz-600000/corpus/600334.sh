x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      (
        {
          printf '%s\0' "88:$x:$1:$#" >&2
          echo "err:$x" >&2
        } >>out 2>&1
        echo "fd:$?"
        cat out
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
    return "$?"
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
