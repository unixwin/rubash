x=by
! false && {
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x$1" in
          a*)
            x+=z
            printf '<%s>\n' "90:$?:$x"
            :
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } >>out 2>&1
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
exit "$?"
