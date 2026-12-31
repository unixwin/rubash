x=ax
for i in 1 2 3; do
  for j in a b; do
    {
      read -r v
      case "$x$1" in
        a*|b*)
          v=$(
            printf '<%s>\n' "57:$x:$i:$j"
            :
          )
          echo "sub:$?:$v"
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if (( i > 1 )); then continue 2; fi
    :
  done
done
exit "$?"
