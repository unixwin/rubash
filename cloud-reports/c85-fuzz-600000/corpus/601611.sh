x=by
(
  set -m
  (
    case "$x$1" in
      a*|b*)
        outer() {
          local x=$1
          inner() {
            local v=$x
            {
              read -r v
              set -o pipefail
              {
                printf '%s\n' "81:$x:$v" >&2
                echo "err:$x" >&2
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            } 2>&1 >out <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer bx
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
