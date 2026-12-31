x=b
case "$x$1" in
  [ab]*)
    (
      set -m
      (
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( n+=1 ))
              printf '%s\n' "17:$?:$x" >&2
              false
            }
            inner "$x" next
            echo "fn:$?:$x"
          }
          outer "$x" b
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        cat out
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
