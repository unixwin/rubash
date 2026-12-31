x=a
for ((i=1;i<=2;i++)); do
  for j in a b; do
    if (( i > 1 )); then continue 2; fi
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    case "$x$1" in
      a*)
        {
          read -r v
          (( n+=1 ))
          printf '%s\n' "92:$x:$i:$j"
          :
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    trap - ERR
    x+=a
  done
done
echo "end:$?:$x"
