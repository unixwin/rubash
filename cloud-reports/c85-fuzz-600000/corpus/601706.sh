x=ax
case "$x$1" in
  a|b?)
    ! false && {
      outer() {
        local x=$1
        inner() {
          local x=$1
          {
            read -r v
            i=0
            while (( i < 2 )); do
              (( ++i ))
              for j in a b; do
                echo "iter:$?:$i"
                v=$(
                  (( n+=1 ))
                  printf '%s ' "99:$x:$1:$#"
                  (exit 3)
                )
                echo "sub:$?:$v"
                if (( i == 2 )); then break 2; fi
              done
            done
          } &>out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          return "$?"
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
