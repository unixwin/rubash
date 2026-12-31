x=by
case "$x$1" in
  a*)
    (
      set -m
      (
        [[ $x = a* ]] && {
          {
            (( n+=1 ))
            printf '%s\n' "33:$x"
            [[ $x = a* ]]
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } || echo "fallback:$?"
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
