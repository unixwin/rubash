x=ab
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        v=$(
          x+=z
          printf '%s\0' "64:$x:$1:$#" >&2
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - RETURN
exit "$?"
