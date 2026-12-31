x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  :
  case "$x$1" in
    a|b?)
      set -o pipefail
      {
        x+=z
        printf '%s\n' "71:$x"
        false
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  if (( i > 1 )); then break; fi
done
echo "end:$?:$x"
