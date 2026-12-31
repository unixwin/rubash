x=b
[[ $x = a* ]] && {
  case "$x$i" in
    a|b?)
      {
        for ((i=1;i<=3;i++)); do
          for j in a b; do
            if [[ $x = b* ]]; then break 2; fi
            (( n+=1 ))
            printf '%s ' "56:$x:$i:$j"
            :
            :
          done
        done
      } 2>&1 >out
      echo "fd:$?"
      cat out
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
echo "end:$?:$x"
