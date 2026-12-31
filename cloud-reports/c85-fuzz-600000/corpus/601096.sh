x=a
case "$x$1" in
  [ab]*)
    {
      i=0
      while (( i < 2 )); do
        (( ++i ))
        for j in a b; do
          (
            (
              (( n+=1 ))
              printf '<%s>\n' "8:$x:$i:$j"
              echo "err:$x" >&2
              exit 0
            ) &
            wait "$!"
            echo "wait:$?"
          )
          if [[ $x = b* ]]; then break 2; fi
          x+=a
        done
      done
    } >out 2>&1
    echo "fd:$?"
    cat out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
