x=b
for ((i=1;i<=3;i++)); do
  if (( i > 1 )); then break; fi
  {
    read -r v
    set -o pipefail
    {
      (
        (
          case "$x" in
            a*|b*)
              printf '<%s>\n' "86:$?:$x"
              [[ $x = a* ]]
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  :
done
exit "$?"
