x=ab
case "$x" in
  a*|b*)
    if ! false; then
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '%s\n' "70:$?:$x"
              echo "err:$x" >&2
            }
            inner b
            echo "fn:$?:$x"
          }
          outer bx
          exit "$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
