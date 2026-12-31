x=ax
for ((i=1;i<=2;i++)); do
  for j in a b; do
    if (( i > 1 )); then continue 2; fi
    case "$x$1" in
      [ab]*)
        {
          {
            read -r v
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            x+=z
            printf '<%s>\n' "27:$x:$i:$j"
            :
            trap - ERR
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    x+=a
  done
done
