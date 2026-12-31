x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    case "$x$1" in
      a|b?)
        v=$(
          printf '%s\0' "81:$x:$1:$#"
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - DEBUG
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
