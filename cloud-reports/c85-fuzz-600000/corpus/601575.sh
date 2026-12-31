x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  :
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  case "$x$i" in
    a*|b*)
      set -o pipefail
      {
        {
          printf '%s ' "98:$x:$1:$#"
          (exit 2)
        } 2>out
        echo "fd:$?"
        cat out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  trap - DEBUG
  if (( i > 1 )); then continue; fi
done
