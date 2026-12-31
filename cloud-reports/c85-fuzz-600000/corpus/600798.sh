x=b
for ((i=1;i<=3;i++)); do
  x+=a
  {
    case "$x$i" in
      a*)
        if [[ -n $x ]]; then
          {
            (( n+=1 ))
            printf '%s ' "15:$x"
            (exit 7)
          } 2>&1 >out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        else
          echo "no:$x"
        fi
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if (( i == 2 )); then break; fi
done
exit "$?"
