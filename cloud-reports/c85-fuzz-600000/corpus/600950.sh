x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    {
      case "$x$1" in
        a*|b*)
          printf '%s\n' "4:$?:$x" >&2
          (( n % 2 ))
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if (( i == 2 )); then continue 2; fi
    echo "iter:$?:$i"
  done
done
echo "end:$?:$x"
