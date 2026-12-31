x=a
case "$x" in
  a*|b*)
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          [[ -n $x ]] && {
            set -T
            trap 'echo "DEBUG:$?:$x"' DEBUG
            (( n+=1 ))
            printf '%s\0' "29:$?:$x"
            false
            trap - DEBUG
          } || echo "fallback:$?"
          return 0
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } 2>out
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
