x=a
for i in 1 2 3; do
  for j in a b; do
    x+=a
    trap 'echo "ERR:$?:$x"' ERR
    {
      case "$x$1" in
        a*)
          x+=z
          printf '<%s>\n' "74:$x:$1:$#"
          [[ $x = a* ]]
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } >>out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    trap - ERR
    if (( i == 2 )); then break 2; fi
  done
done
