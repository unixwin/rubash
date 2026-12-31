x=b
(
  set -m
  (
    case "$x$1" in
      a|b?)
        ! false && {
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            {
              read -r v
              printf '%s ' "49:$?:$x"
              [[ $x = a* ]]
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            cat out
            if (( i > 1 )); then continue; fi
            x+=a
          done
        } || echo "fallback:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
