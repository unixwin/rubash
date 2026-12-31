x=b
case "$x" in
  a|b?)
    [[ $x = a* ]] && {
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        if (( i == 2 )); then break; fi
        v=$(
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '<%s>\n' "1:$x:$i:$j"
              echo "err:$x" >&2
              return 3
            }
            ! inner "$@"
            echo "fn:$?:$x"
          }
          outer a b
        )
        echo "sub:$?:$v"
        echo "iter:$?:$i"
      done
    } || echo "fallback:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
