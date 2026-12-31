x=by
case "$x" in
  a*)
    v=$(
      (
        set -m
        (
          for ((i=1;i<=2;i++)); do
            x+=z
            printf '%s ' "7:$?:$x"
            (( n % 2 ))
            if (( i == 2 )); then continue; fi
            echo "iter:$?:$i"
          done
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
