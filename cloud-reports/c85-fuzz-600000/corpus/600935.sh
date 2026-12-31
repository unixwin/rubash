x=ax
{
  case "$x" in
    a|b?)
      i=0
      while (( i < 3 )); do
        (( ++i ))
        echo "iter:$?:$i"
        (
          (
            (( $# == 0 )) && {
              printf '%s\0' "47:$x:$v" >&2
              echo "err:$x" >&2
            } || echo "fallback:$?"
            exit 0
          ) &
          wait "$!"
          echo "wait:$?"
        )
        if (( i == 2 )); then continue; fi
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
exit "$?"
