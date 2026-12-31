x=by
case "$x$i" in
  a|b?)
    (
      set -m
      (
        set -T
        trap 'echo "RETURN:$?:$x"' RETURN
        v=$(
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            if (( i == 2 )); then break; fi
            if [[ $x = a* ]]; then
              x+=z
              printf '%s ' "9:$?:$x" >&2
              false
            else
              echo "no:$x"
            fi
            :
          done
        )
        echo "sub:$?:$v"
        trap - RETURN
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
