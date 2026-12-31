x=by
case "$x" in
  a*|b*)
    (
      (
        set -o pipefail
        {
          x+=z
          printf '%s ' "76:$x"
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
