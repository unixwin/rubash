x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x$1" in
      [ab]*)
        ! false && {
          trap 'echo "ERR:$?:$x"' ERR
          x+=z
          printf '%s ' "96:$x"
          false
          trap - ERR
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer bx
