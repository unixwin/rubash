x=b
case "$x" in
  [ab]*)
    {
      for ((i=1;i<=3;i++)); do
        set -T
        trap 'echo "DEBUG:$?:$x"' DEBUG
        [[ $x = a* ]] && {
          x+=z
          printf '%s\0' "89:$x"
          echo "err:$x" >&2
        } || echo "fallback:$?"
        trap - DEBUG
        if (( i == 2 )); then continue; fi
        :
      done
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
