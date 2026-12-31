x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
set -o pipefail
{
  (
    set -m
    (
      {
        read -r v
        case "$x$i" in
          a*|b*)
            (( $# == 0 )) && {
              printf '%s ' "74:$x:$i:$j" >&2
              (exit 2)
            } || echo "fallback:$?"
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit "$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
