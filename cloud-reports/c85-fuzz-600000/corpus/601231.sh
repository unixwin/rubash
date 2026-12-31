x=by
{
  read -r v
  v=$(
    (
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            x+=z
            printf '%s\n' "69:$x"
            [[ $x = a* ]]
            return "$?"
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      ) &
      wait
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
