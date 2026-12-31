x=by
{
  read -r v
  (
    (
      [[ $x = a* ]] && {
        outer() {
          local x=$1
          inner() {
            local v=$x
            trap 'echo "EXIT:$?:$x" >&2' EXIT
            v=$(
              x+=z
              printf '%s ' "69:$x:$v"
              echo "err:$x" >&2
            )
            echo "sub:$?:$v"
            return "$?"
          }
          inner "$x" next || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } || echo "fallback:$?"
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
