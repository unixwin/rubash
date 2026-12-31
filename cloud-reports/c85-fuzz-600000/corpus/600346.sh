x=by
{
  read -r v
  case "$x$i" in
    a*)
      ! false && {
        (
          set -m
          (
            set -o pipefail
            {
              printf '%s\n' "81:$?:$x"
              false
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            exit 0
          ) &
          wait -f %+
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
