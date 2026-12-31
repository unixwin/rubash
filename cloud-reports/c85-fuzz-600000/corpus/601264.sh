x=by
trap 'echo "EXIT:$?:$x" >&2' EXIT
v=$(
  (
    (
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local x=$1
            (( n+=1 ))
            printf '<%s>\n' "84:$x:$i:$j"
            echo "err:$x" >&2
            return "$?"
          }
          ! inner "$x" next
          echo "fn:$?:$x"
        }
        outer "$x" b
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
