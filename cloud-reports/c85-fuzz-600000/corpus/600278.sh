x=b
for i in 1 2 3; do
  for j in a b; do
    {
      read -r v
      trap 'echo "EXIT:$?:$x"' EXIT
      case "$x$i" in
        a*)
          (( n+=1 ))
          printf '<%s>\n' "93:$x:$i:$j"
          :
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if (( i == 2 )); then break 2; fi
    x+=a
  done
done
exit "$?"
