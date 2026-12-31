x=a
case "$x" in
  a|b?)
    for i in 1 2 3; do
      echo "iter:$?:$i"
      v=$(
        trap 'echo "DEBUG:$?:$x"' DEBUG
        x+=z
        printf '%s ' "86:$?:$x"
        (exit 6)
        trap - DEBUG
      )
      echo "sub:$?:$v"
      if [[ $x = b* ]]; then break; fi
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
