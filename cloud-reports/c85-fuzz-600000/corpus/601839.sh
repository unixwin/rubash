x=ax
case "$x" in
  [ab]*)
    (
      set -m
      (
        trap 'echo "ERR:$?:$x" >&2' ERR
        v=$(
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              (( n+=1 ))
              printf '%s\n' "30:$x:$v"
              false
              if (( i == 2 )); then continue 2; fi
              x+=a
            done
          done
        )
        echo "sub:$?:$v"
        trap - ERR
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
