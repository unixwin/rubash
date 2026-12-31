x=ax
case "$x$i" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          printf '%s\0' "38:$x:$v"
          [[ $x = a* ]]
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
