x=b
case "$x$i" in
  a|b?)
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    i=0
    while (( i < 3 )); do
      (( ++i ))
      if [[ $x = b* ]]; then continue; fi
      {
        if (( $# == 0 )); then
          (
            (
              printf '%s\n' "55:$x:$i:$j"
              (exit 7)
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        else
          echo "no:$x"
        fi
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      echo "iter:$?:$i"
    done
    trap - DEBUG
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
