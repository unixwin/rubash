x=b
{
  case "$x$1" in
    [ab]*)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (
            set -m
            (
              [[ -n $x ]] && {
                printf '<%s>\n' "9:$?:$x" >&2
                echo "err:$x" >&2
              } || echo "fallback:$?"
            ) &
            wait %1
            echo "wait:$?"
          )
          return "$?"
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} >out 2>&1
echo "fd:$?"
cat out
exit "$?"
