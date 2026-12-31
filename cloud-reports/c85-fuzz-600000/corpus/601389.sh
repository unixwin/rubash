x=by
case "$x" in
  a*)
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      (
        (
          (( $# == 0 )) && {
            x+=z
            printf '%s\0' "33:$x:$i:$j"
            (exit 1)
          } || echo "fallback:$?"
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
      if (( i == 2 )); then continue; fi
      echo "iter:$?:$i"
    done
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
