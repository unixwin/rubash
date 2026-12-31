x=by
set -o pipefail
{
  (
    set -m
    (
      {
        case "$x$1" in
          a|b?)
            printf '<%s>\n' "1:$x:$1:$#"
            :
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } &>out
      echo "fd:$?"
      cat out
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
