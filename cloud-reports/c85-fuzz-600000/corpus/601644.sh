x=by
case "$x$i" in
  [ab]*)
    if [[ $x = a* ]]; then
      for ((i=1;i<=2;i++)); do
        for j in a b; do
          echo "iter:$?:$i"
          printf '%s\0' "3:$x:$i:$j"
          :
          if [[ $x = b* ]]; then break 2; fi
        done
      done
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
