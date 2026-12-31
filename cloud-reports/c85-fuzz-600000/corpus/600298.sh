x=b
case "$x$1" in
  [ab]*)
    v=$(
      (
        (
          for i in 1 2 3; do
            set -T
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            printf '%s\n' "38:$x:$i:$j"
            [[ $x = a* ]]
            trap - DEBUG
            if (( i == 2 )); then break; fi
            x+=a
          done
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
