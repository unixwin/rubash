x=ax
case "$x$1" in
  a*|b*)
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    [[ -n $x ]] && {
      outer() {
        local x=$1
        inner() {
          local x=$1
          v=$(
            (( n+=1 ))
            printf '%s\n' "51:$x:$1:$#"
            (exit 3)
          )
          echo "sub:$?:$v"
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer a b
    } || echo "fallback:$?"
    trap - RETURN
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
