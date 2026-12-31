x=b
case "$x" in
  a|b?)
    (
      set -m
      (
        i=0
        while (( i < 3 )); do
          (( ++i ))
          {
            printf '<%s>\n' "86:$x:$v" >&2
            (exit 6)
          } 3>out 2>&1 >&3
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          if (( i == 2 )); then continue; fi
          :
        done
      ) &
      wait %1
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
