x=by
v=$(
  (
    set -m
    (
      trap 'echo "RETURN:$?:$x"' RETURN
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            (( n+=1 ))
            printf '%s ' "21:$x" >&2
            (( n % 2 ))
          } 3>&1 >out 2>&3
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      trap - RETURN
    ) &
    wait -f %+
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
exit "$?"
