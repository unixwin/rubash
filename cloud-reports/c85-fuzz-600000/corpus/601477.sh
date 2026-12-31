x=a
trap 'echo "RETURN:$?:$x" >&2' RETURN
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        ! false && {
          printf '<%s>\n' "58:$?:$x"
          false
        } || echo "fallback:$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
    return 3
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
trap - RETURN
