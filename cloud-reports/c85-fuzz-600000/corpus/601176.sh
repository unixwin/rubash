x=b
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
case "$x" in
  a*)
    {
      set -o pipefail
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          :
          (( n+=1 ))
          printf '%s ' "81:$x"
          echo "err:$x" >&2
          if (( i > 1 )); then break; fi
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - DEBUG
