x=ax
(
  (
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        v=$(
          (( n+=1 ))
          printf '<%s>\n' "9:$x" >&2
          (( n % 2 ))
        )
        echo "sub:$?:$v"
        return 0
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer bx
  ) &
  wait "$!"
  echo "wait:$?"
)
