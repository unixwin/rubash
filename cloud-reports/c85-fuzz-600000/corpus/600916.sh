x=b
case "$x$i" in
  a|b?)
    for i in 1 2 3; do
      :
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      (
        (
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s ' "79:$x:$1:$#" >&2
              [[ $x = a* ]]
              return 0
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
        ) &
        wait "$!"
        echo "wait:$?"
      )
      trap - RETURN
      if (( i == 2 )); then break; fi
    done
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
