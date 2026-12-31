x=a
case "$x$1" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "RETURN:$?:$x"' RETURN
        {
          read -r v
          printf '<%s>\n' "54:$x:$i:$j"
          (exit 6)
        } >>out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        trap - RETURN
        return 0
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer bx
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
