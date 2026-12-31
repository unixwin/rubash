x=ab
trap 'echo "ERR:$?:$x"' ERR
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (( n+=1 ))
        printf '<%s>\n' "76:$x:$i:$j"
        (exit 4)
        return 3
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
trap - ERR
exit "$?"
