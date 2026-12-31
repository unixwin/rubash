x=ab
case "$x$1" in
  a|b?)
    {
      read -r v
      if [[ $x = a* ]]; then
        outer() {
          local x=$1
          inner() {
            local x=$1
            v=$(
              x+=z
              printf '%s\0' "35:$x:$i:$j"
              (exit 3)
            )
            echo "sub:$?:$v"
          }
          inner a "$x" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer a b
      else
        echo "no:$x"
      fi
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
