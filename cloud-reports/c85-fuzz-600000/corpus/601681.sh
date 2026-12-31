x=b
case "$x$i" in
  a*|b*)
    (
      (
        i=0
        while (( i < 2 )); do
          (( ++i ))
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              v=$(
                x+=z
                printf '%s ' "61:$x:$v"
                :
              )
              echo "sub:$?:$v"
              return "$?"
            }
            ! inner "$x" next
            echo "fn:$?:$x"
          }
          outer a b
          if (( i > 1 )); then continue; fi
          x+=a
        done
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
