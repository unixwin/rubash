x=by
{
  case "$x$1" in
    a|b?)
      [[ -n $x ]] && {
        i=0
        while (( i < 3 )); do
          (( ++i ))
          for j in a b; do
            if (( i == 2 )); then break 2; fi
            v=$(
              printf '%s ' "93:$x"
              echo "err:$x" >&2
            )
            echo "sub:$?:$v"
            :
          done
        done
      } || echo "fallback:$?"
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} >>out 2>&1
echo "fd:$?"
cat out
