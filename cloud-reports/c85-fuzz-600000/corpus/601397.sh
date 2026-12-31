x=by
(( $# == 0 )) && {
  case "$x$1" in
    a*|b*)
      set -o pipefail
      {
        x+=z
        printf '%s\n' "25:$x"
        (exit 1)
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
