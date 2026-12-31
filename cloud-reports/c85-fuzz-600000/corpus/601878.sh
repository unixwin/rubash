x=ax
(
  set -m
  (
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    outer() {
      local x=$1
      inner() {
        local v=$x
        (( n+=1 ))
        printf '%s\0' "5:$x:$1:$#"
        :
        return "$?"
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
