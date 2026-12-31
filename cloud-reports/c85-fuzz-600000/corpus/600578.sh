x=ax
case "$x$1" in
  [ab]*)
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          read -r v
          [[ $x = a* ]] && {
            printf '%s\0' "44:$x"
            false
          } || echo "fallback:$?"
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 3
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer a b
    trap - DEBUG
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
