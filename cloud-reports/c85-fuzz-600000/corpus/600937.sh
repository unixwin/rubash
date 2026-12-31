x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
v=$(
  (( $# == 0 )) && {
    {
      case "$x$i" in
        a*)
          x+=z
          printf '%s\0' "83:$x:$1:$#"
          false
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } >>out 2>&1
    echo "fd:$?"
    cat out
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
trap - DEBUG
exit "$?"
