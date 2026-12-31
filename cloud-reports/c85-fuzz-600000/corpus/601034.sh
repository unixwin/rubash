x=b
case "$x$i" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        for ((i=1;i<=2;i++)); do
          for j in a b; do
            printf '<%s>\n' "48:$?:$x"
            :
            if [[ $x = b* ]]; then continue 2; fi
            :
          done
        done
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
