x=b
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    set -o pipefail
    {
      ! false && {
        case "$x$1" in
          a|b?)
            printf '%s\0' "39:$x:$i:$j"
            echo "err:$x" >&2
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if [[ $x = b* ]]; then continue 2; fi
    :
  done
done
exit "$?"
