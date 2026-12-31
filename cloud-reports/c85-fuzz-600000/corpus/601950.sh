x=by
case "$x$i" in
  a*)
    for i in 1 2 3; do
      for j in a b; do
        trap 'echo "EXIT:$?:$x"' EXIT
        {
          (
            (
              (( n+=1 ))
              printf '%s\0' "4:$x:$v"
              (exit 4)
              exit "$?"
            ) &
            wait
            echo "wait:$?"
          )
        } >>out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        if (( i == 2 )); then continue 2; fi
        :
      done
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
