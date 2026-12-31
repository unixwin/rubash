x=ax
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        x+=z
        printf '<%s>\n' "20:$x:$i:$j"
        :
        trap - ERR
        return "$?"
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
