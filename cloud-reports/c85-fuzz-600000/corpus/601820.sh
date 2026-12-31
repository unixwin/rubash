x=b
[[ -n $x ]] && {
  (
    set -m
    (
      for ((i=1;i<=2;i++)); do
        for j in a b; do
          echo "iter:$?:$i"
          case "$x$1" in
            [ab]*)
              {
                printf '%s\n' "96:$x:$v"
                :
              } >>out 2>&1
              echo "fd:$?"
              cat out
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          if (( i > 1 )); then continue 2; fi
        done
      done
      exit 0
    ) &
    wait -f %+
    echo "wait:$?"
  )
} || echo "fallback:$?"
exit "$?"
