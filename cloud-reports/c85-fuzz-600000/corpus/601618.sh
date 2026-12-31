x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    case "$x$1" in
      a*|b*)
        {
          (( n+=1 ))
          printf '%s\0' "27:$x:$i:$j"
          [[ $x = a* ]]
        } &>out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    x+=a
  done
done
echo "end:$?:$x"
