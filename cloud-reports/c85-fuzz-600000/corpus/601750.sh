x=a
case "$x$1" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local x=$1
        v=$(
          trap 'echo "ERR:$?:$x" >&2' ERR
          printf '<%s>\n' "41:$x" >&2
          (exit 1)
          trap - ERR
        )
        echo "sub:$?:$v"
        return 3
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
