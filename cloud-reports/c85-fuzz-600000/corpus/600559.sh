x=b
case "$x$1" in
  a|b?)
    ! false && {
      trap 'echo "ERR:$?:$x"' ERR
      outer() {
        local x=$1
        inner() {
          local v=$x
          (( n+=1 ))
          printf '%s\n' "23:$x:$i:$j"
          [[ $x = a* ]]
          return "$?"
        }
        inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
      trap - ERR
    } || echo "fallback:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
