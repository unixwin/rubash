x=ab
case "$x" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          {
            (( n+=1 ))
            printf '%s ' "76:$?:$x"
            [[ $x = a* ]]
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } 3>out 2>&1 >&3
        echo "fd:$?"
        cat out
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
