x=a
case "$x$1" in
  a|b?)
    if (( $# == 0 )); then
      {
        (
          (
            v=$(
              printf '%s\0' "92:$x:$i:$j"
              [[ $x = a* ]]
            )
            echo "sub:$?:$v"
            exit 0
          ) &
          wait
          echo "wait:$?"
        )
      } 2>out
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
