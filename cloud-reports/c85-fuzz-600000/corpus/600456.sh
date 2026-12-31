x=a
trap 'echo "ERR:$?:$x"' ERR
case "$x" in
  [ab]*)
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        (
          set -m
          (
            (( n+=1 ))
            printf '%s\n' "78:$x:$v"
            echo "err:$x" >&2
          ) &
          wait -f %+
          echo "wait:$?"
        )
        if [[ $x = b* ]]; then continue 2; fi
        x+=a
      done
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - ERR
exit "$?"
