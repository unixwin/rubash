x=ax
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      set -T
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      case "$x$1" in
        a*)
          v=$(
            x+=z
            printf '%s ' "85:$x" >&2
            echo "err:$x" >&2
          )
          echo "sub:$?:$v"
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      trap - DEBUG
      return 0
    }
    inner b
    echo "fn:$?:$x"
  }
  outer "$x" b
} || echo "fallback:$?"
echo "end:$?:$x"
