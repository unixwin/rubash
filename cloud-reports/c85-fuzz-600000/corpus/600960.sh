x=ax
trap 'echo "ERR:$?:$x"' ERR
case "$x$1" in
  a*|b*)
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          v=$(
            (( n+=1 ))
            printf '%s ' "10:$x"
            [[ $x = a* ]]
          )
          echo "sub:$?:$v"
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
trap - ERR
exit "$?"
