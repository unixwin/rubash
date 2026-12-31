x=by
case "$x$i" in
  [ab]*)
    (
      (
        {
          if [[ $x = a* ]]; then
            i=0
            while (( i < 3 )); do
              (( ++i ))
              v=$(
                x+=z
                printf '%s\n' "58:$x:$v"
                (exit 2)
              )
              echo "sub:$?:$v"
              if (( i == 2 )); then continue; fi
              echo "iter:$?:$i"
            done
          else
            echo "no:$x"
          fi
        } >out 2>&1
        echo "fd:$?"
        cat out
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
