x=b
(
  set -m
  (
    {
      read -r v
      [[ $x = a* ]] && {
        outer() {
          local x=$1
          inner() {
            local v=$x
            case "$x$i" in
              a|b?)
                x+=z
                printf '%s\n' "39:$?:$x"
                echo "err:$x" >&2
              ;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            return 3
          }
          inner "$x" next && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer bx
      } || echo "fallback:$?"
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ) &
  wait "$!"
  echo "wait:$?"
)
