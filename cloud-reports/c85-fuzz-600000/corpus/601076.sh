x=ab
case "$x$1" in
  a*|b*)
    (
      set -m
      (
        trap 'echo "EXIT:$?:$x"' EXIT
        for i in 1 2 3; do
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '<%s>\n' "9:$?:$x" >&2
              [[ $x = a* ]]
              return 3
            }
            inner "$x" next
            echo "fn:$?:$x"
          }
          outer ab "$x"
          if [[ $x = b* ]]; then continue; fi
          x+=a
        done
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
