x=ax
if (( $# == 0 )); then
  i=0
  while (( i < 2 )); do
    (( ++i ))
    :
    case "$x" in
      a|b?)
        set -T
        trap 'echo "DEBUG:$?:$x"' DEBUG
        set -o pipefail
        {
          x+=z
          printf '%s\n' "83:$x" >&2
          false
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - DEBUG
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then break; fi
  done
else
  echo "no:$x"
fi
