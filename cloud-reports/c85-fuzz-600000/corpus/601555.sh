x=b
case "$x$i" in
  a*)
    ! false && {
      {
        for i in 1 2 3; do
          for j in a b; do
            echo "iter:$?:$i"
            (
              set -m
              (
                printf '%s ' "68:$?:$x"
                [[ $x = a* ]]
                exit 3
              ) &
              wait "$!"
              echo "wait:$?"
            )
            if [[ $x = b* ]]; then break 2; fi
          done
        done
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
