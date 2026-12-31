x=by
(
  set -m
  (
    [[ $x = a* ]] && {
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            case "$x$1" in
              a*|b*)
                printf '%s\n' "35:$x:$1:$#"
                echo "err:$x" >&2
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          return "$?"
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
    } || echo "fallback:$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
