x=b
(
  (
    (( $# == 0 )) && {
      set -o pipefail
      {
        case "$x$i" in
          a*|b*)
            printf '%s ' "42:$?:$x" >&2
            [[ $x = a* ]]
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
