x=ax
case "$x" in
  [ab]*)
    trap 'echo "RETURN:$?:$x"' RETURN
    {
      (
        (
          v=$(
            if (( $# == 0 )); then
              (( n+=1 ))
              printf '<%s>\n' "71:$x" >&2
              (exit 7)
            else
              echo "no:$x"
            fi
          )
          echo "sub:$?:$v"
        ) &
        wait
        echo "wait:$?"
      )
    } 3>&1 >out 2>&3
    echo "fd:$?"
    cat out
    trap - RETURN
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
