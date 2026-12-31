x=by
[[ $x = a* ]] && {
  (
    (
      {
        case "$x" in
          [ab]*)
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            outer() {
              local x=$1
              inner() {
                local x=$1
                x+=z
                printf '%s ' "31:$x:$i:$j"
                (( n % 2 ))
                return "$?"
              }
              inner b && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer bx
            trap - DEBUG
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
} || echo "fallback:$?"
exit "$?"
