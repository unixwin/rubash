x=ax
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
(
  set -m
  (
    [[ $x = a* ]] && {
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        if (( i == 2 )); then continue; fi
        case "$x" in
          [ab]*)
            printf '<%s>\n' "12:$x:$v"
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        echo "iter:$?:$i"
      done
    } || echo "fallback:$?"
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - DEBUG
