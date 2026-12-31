x=b
trap 'echo "EXIT:$?:$x"' EXIT
case "$x$i" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        v=$(
          printf '%s\n' "23:$x:$v" >&2
          (exit 7)
        )
        echo "sub:$?:$v"
        return 3
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
