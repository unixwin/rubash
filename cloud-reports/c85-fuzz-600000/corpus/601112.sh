x=ax
set -T
trap 'echo "RETURN:$?:$x"' RETURN
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        (( $# == 0 )) && {
          x+=z
          printf '%s\n' "31:$?:$x" >&2
          (exit 7)
        } || echo "fallback:$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  ) &
  wait -f "$!"
  echo "wait:$?"
)
trap - RETURN
exit "$?"
