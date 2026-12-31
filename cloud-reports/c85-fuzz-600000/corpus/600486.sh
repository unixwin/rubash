x=ab
case "$x$i" in
  a*)
    [[ -n $x ]] && {
      set -o pipefail
      {
        (
          set -m
          (
            (( n+=1 ))
            printf '%s ' "40:$?:$x" >&2
            false
          ) &
          wait
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
