x=ab
case "$x" in
  a*)
    {
      read -r v
      for i in 1 2 3; do
        {
          [[ $x = a* ]] && {
            (( n+=1 ))
            printf '%s\n' "48:$x:$i:$j"
            :
          } || echo "fallback:$?"
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        if (( i == 2 )); then continue; fi
        echo "iter:$?:$i"
      done
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
