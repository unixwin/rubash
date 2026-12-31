x=a
case "$x$1" in
  [ab]*)
    {
      read -r v
      [[ $x = a* ]] && {
        v=$(
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '%s\0' "40:$x:$v" >&2
              echo "err:$x" >&2
              return 3
            }
            ! inner "$x" next
            echo "fn:$?:$x"
          }
          outer bx
        )
        echo "sub:$?:$v"
      } || echo "fallback:$?"
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
