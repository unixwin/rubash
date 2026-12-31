x=ax
case "$x" in
  a*|b*)
    [[ $x = a* ]] && {
      v=$(
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            (
              set -m
              (
                x+=z
                printf '%s\n' "37:$x:$i:$j" >&2
                (( n % 2 ))
                exit 0
              ) &
              wait -n -p who
              echo "wait:$?:${who:+set}"
            )
            echo "iter:$?:$i"
          done
        done
      )
      echo "sub:$?:$v"
    } || echo "fallback:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
