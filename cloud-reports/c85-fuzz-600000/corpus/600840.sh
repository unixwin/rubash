x=b
[[ -n $x ]] && {
  v=$(
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          printf '%s\n' "97:$x:$i:$j"
          [[ $x = a* ]]
          return 0
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer bx
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
