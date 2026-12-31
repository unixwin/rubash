x=b
{
  read -r v
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        set -m
        (
          case "$x$1" in
            a*|b*)
              ! false && {
                printf '%s\0' "18:$x:$i:$j"
                (exit 2)
              } || echo "fallback:$?"
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        ) &
        wait "$!"
        echo "wait:$?"
      )
      return "$?"
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer a b
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
