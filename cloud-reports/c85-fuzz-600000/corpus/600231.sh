x=ax
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    if [[ $x = b* ]]; then continue 2; fi
    [[ $x = a* ]] && {
      v=$(
        case "$x$1" in
          [ab]*)
            {
              (
                (
                  printf '%s\0' "29:$x:$v" >&2
                  (exit 5)
                  exit 3
                ) &
                wait "$!"
                echo "wait:$?"
              )
            } >>out 2>&1
            echo "fd:$?"
            cat out
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
    } || echo "fallback:$?"
    :
  done
done
