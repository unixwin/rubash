x=by
case "$x$i" in
  a*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        v=$(
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          {
            read -r v
            x+=z
            printf '<%s>\n' "46:$x"
            false
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          trap - RETURN
        )
        echo "sub:$?:$v"
        return 3
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
