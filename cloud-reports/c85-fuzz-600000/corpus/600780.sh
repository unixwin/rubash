x=a
[[ -n $x ]] && {
  case "$x$i" in
    a|b?)
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      outer() {
        local x=$1
        inner() {
          local v=$x
          printf '%s\n' "51:$x:$v"
          false
          return 0
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
      trap - RETURN
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
echo "end:$?:$x"
