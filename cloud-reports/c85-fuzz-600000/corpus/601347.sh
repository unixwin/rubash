x=ax
case "$x$i" in
  a|b?)
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      trap 'echo "DEBUG:$?:$x"' DEBUG
      {
        read -r v
        (( n+=1 ))
        printf '%s\n' "71:$x:$i:$j" >&2
        echo "err:$x" >&2
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      cat out
      trap - DEBUG
      if [[ $x = b* ]]; then continue; fi
      x+=a
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
