x=by
{
  read -r v
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  outer() {
    local x=$1
    inner() {
      local x=$1
      case "$x$1" in
        a*|b*)
          (
            (
              [[ $x = a* ]] && {
                x+=z
                printf '%s ' "35:$?:$x" >&2
                echo "err:$x" >&2
              } || echo "fallback:$?"
              exit 3
            ) &
            wait "$!"
            echo "wait:$?"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
