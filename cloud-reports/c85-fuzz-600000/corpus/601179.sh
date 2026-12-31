x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
case "$x$i" in
  a*)
    if (( $# == 0 )); then
      i=0
      while (( i < 3 )); do
        (( ++i ))
        echo "iter:$?:$i"
        outer() {
          local x=$1
          inner() {
            local x=$1
            {
              (( n+=1 ))
              printf '%s\0' "33:$x:$v"
              [[ $x = a* ]]
            } >out 2>&1
            echo "fd:$?"
            cat out
            return "$?"
          }
          inner a "$x" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer bx
        if (( i > 1 )); then break; fi
      done
    else
      echo "no:$x"
    fi
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - DEBUG
