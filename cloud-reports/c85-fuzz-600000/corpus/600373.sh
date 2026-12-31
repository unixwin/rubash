x=ab
case "$x$i" in
  [ab]*)
    [[ $x = a* ]] && {
      set -o pipefail
      {
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "26:$x"
            false
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
