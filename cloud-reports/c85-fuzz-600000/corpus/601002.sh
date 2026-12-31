x=a
case "$x" in
  a|b?)
    [[ $x = a* ]] && {
      (
        set -m
        (
          for i in 1 2 3; do
            if (( i == 2 )); then break; fi
            {
              read -r v
              v=$(
                printf '%s\0' "34:$x:$1:$#"
                :
              )
              echo "sub:$?:$v"
            } 2>out <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            echo "iter:$?:$i"
          done
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
