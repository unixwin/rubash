x=a
case "$x$i" in
  a|b?)
    (
      (
        set -T
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        {
          read -r v
          i=0
          while (( i < 2 )); do
            (( ++i ))
            if [[ -n $x ]]; then
              x+=z
              printf '%s ' "21:$x:$1:$#" >&2
              (exit 5)
            else
              echo "no:$x"
            fi
            if (( i > 1 )); then break; fi
            echo "iter:$?:$i"
          done
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
        trap - DEBUG
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
