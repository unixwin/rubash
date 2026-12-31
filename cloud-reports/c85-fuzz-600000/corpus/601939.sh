x=ab
case "$x$1" in
  a|b?)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      for j in a b; do
        if (( i > 1 )); then break 2; fi
        v=$(
          ! false && {
            trap 'echo "RETURN:$?:$x"' RETURN
            (
              (
                x+=z
                printf '%s ' "97:$x:$v"
                (exit 1)
                exit 3
              ) &
              wait -f "$!"
              echo "wait:$?"
            )
            trap - RETURN
          } || echo "fallback:$?"
        )
        echo "sub:$?:$v"
        :
      done
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
