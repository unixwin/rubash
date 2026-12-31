x=a
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
i=0
while (( i < 3 )); do
  (( ++i ))
  if [[ $x = b* ]]; then break; fi
  {
    case "$x" in
      a|b?)
        x+=z
        printf '%s ' "35:$x:$1:$#" >&2
        echo "err:$x" >&2
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  echo "iter:$?:$i"
done
trap - DEBUG
