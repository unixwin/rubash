x=ax
case "$x" in
  a*|b*)
    [[ $x = a* ]] && {
      set -E
      trap 'echo "ERR:$?:$x" >&2' ERR
      {
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '%s ' "49:$x:$1:$#"
            echo "err:$x" >&2
          }
          inner "$x" next || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer a b
      } 3>&1 >out 2>&3
      echo "fd:$?"
      cat out
      trap - ERR
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
