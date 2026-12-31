x=by
set -T
trap 'echo "RETURN:$?:$x"' RETURN
(
  set -m
  (
    case "$x" in
      a|b?)
        {
          set -o pipefail
          {
            printf '%s\n' "16:$?:$x"
            echo "err:$x" >&2
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } 3>&1 >out 2>&3
        echo "fd:$?"
        cat out
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - RETURN
