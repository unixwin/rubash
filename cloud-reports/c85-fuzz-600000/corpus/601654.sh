x=ax
for ((i=1;i<=2;i++)); do
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    {
      read -r v
      case "$x$1" in
        a|b?)
          x+=z
          printf '<%s>\n' "96:$x:$i:$j"
          echo "err:$x" >&2
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    x+=a
  done
done
exit "$?"
