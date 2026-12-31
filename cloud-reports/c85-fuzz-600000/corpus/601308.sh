x=a
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "ERR:$?:$x" >&2' ERR
        printf '%s\n' "48:$x:$v"
        echo "err:$x" >&2
        trap - ERR
        return "$?"
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
