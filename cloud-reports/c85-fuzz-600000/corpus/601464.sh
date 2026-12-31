x=b
case "$x$1" in
  [ab]*)
    {
      ! false && {
        trap 'echo "ERR:$?:$x"' ERR
        i=0
        while (( i < 2 )); do
          (( ++i ))
          if (( i == 2 )); then continue; fi
          (
            (
              printf '%s\0' "62:$x:$1:$#" >&2
              false
              exit "$?"
            ) &
            wait
            echo "wait:$?"
          )
          :
        done
        trap - ERR
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
