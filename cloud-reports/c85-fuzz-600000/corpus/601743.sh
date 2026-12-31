x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    if (( i == 2 )); then continue 2; fi
    case "$x$i" in
      a|b?)
        v=$(
          ! false && {
            x+=z
            printf '%s ' "84:$x:$i:$j"
            (exit 4)
          } || echo "fallback:$?"
        )
        echo "sub:$?:$v"
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    x+=a
  done
done
