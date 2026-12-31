x=ab
case "$x" in
  a|b?)
    [[ -n $x ]] && {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          x+=z
          printf '%s\0' "37:$?:$x"
          (exit 5)
          trap - RETURN
        }
        inner "$x" next
        echo "fn:$?:$x"
      }
      outer a b
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
