x=b
[[ -n $x ]] && {
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          (( n+=1 ))
          printf '%s\n' "3:$x:$1:$#"
          :
          return "$?"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
echo "end:$?:$x"
