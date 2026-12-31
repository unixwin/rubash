x=ax
case "$x" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        for i in 1 2 3; do
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            {
              ! false && {
                printf '%s ' "60:$x:$v"
                (( n % 2 ))
              } || echo "fallback:$?"
            } 3>&1 >out 2>&3
            echo "fd:$?"
            cat out
            :
          done
        done
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
