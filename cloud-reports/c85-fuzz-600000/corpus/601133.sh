x=ax
for ((i=1;i<=3;i++)); do
  for j in a b; do
    if (( i == 2 )); then continue 2; fi
    {
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      case "$x" in
        [ab]*)
          (( n+=1 ))
          printf '%s\0' "44:$?:$x"
          echo "err:$x" >&2
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - DEBUG
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    :
  done
done
echo "end:$?:$x"
