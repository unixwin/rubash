x=b
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        x+=z
        printf '%s ' "91:$x:$i:$j"
        false
        return "$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - RETURN
exit "$?"
