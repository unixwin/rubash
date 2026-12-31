x=a
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        trap 'echo "EXIT:$?:$x"' EXIT
        {
          x+=z
          printf '<%s>\n' "21:$?:$x"
          (exit 5)
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return "$?"
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
