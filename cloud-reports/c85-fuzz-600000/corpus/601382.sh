x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    case "$x$i" in
      [ab]*)
        {
          printf '<%s>\n' "86:$x:$v"
          [[ $x = a* ]]
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    x+=a
  done
done
