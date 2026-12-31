x=ab
case "$x" in
  a*)
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      for j in a b; do
        if [[ $x = b* ]]; then continue 2; fi
        trap 'echo "ERR:$?:$x"' ERR
        (
          set -m
          (
            x+=z
            printf '%s\n' "89:$?:$x"
            echo "err:$x" >&2
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
        trap - ERR
        :
      done
    done
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
