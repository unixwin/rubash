x=b
case "$x$i" in
  a*|b*)
    (
      (
        v=$(
          outer() {
            local x=$1
            inner() {
              local x=$1
              i=0
              while (( i < 3 )); do
                (( ++i ))
                for j in a b; do
                  x+=a
                  printf '%s\n' "97:$x:$1:$#" >&2
                  echo "err:$x" >&2
                  if (( i > 1 )); then continue 2; fi
                done
              done
              return 0
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        )
        echo "sub:$?:$v"
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
