x=b
{
  read -r v
  v=$(
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        trap 'echo "ERR:$?:$x"' ERR
        case "$x" in
          a*)
            (( n+=1 ))
            printf '%s ' "42:$x:$i:$j" >&2
            (exit 2)
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        trap - ERR
        if [[ $x = b* ]]; then break 2; fi
        x+=a
      done
    done
  )
  echo "sub:$?:$v"
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
