x=ab
case "$x" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          (( n+=1 ))
          printf '<%s>\n' "21:$x:$i:$j"
          (exit 5)
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return 3
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
