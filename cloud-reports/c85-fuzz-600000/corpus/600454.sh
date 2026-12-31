x=by
{
  read -r v
  set -o pipefail
  {
    trap 'echo "DEBUG:$?:$x"' DEBUG
    for i in 1 2 3; do
      for j in a b; do
        if (( i == 2 )); then break 2; fi
        case "$x$i" in
          a|b?)
            printf '%s ' "44:$x:$i:$j"
            false
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        x+=a
      done
    done
    trap - DEBUG
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
