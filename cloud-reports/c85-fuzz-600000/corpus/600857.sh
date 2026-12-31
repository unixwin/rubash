x=by
{
  read -r v
  ! false && {
    trap 'echo "ERR:$?:$x" >&2' ERR
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        if (( i > 1 )); then break 2; fi
        (( n+=1 ))
        printf '%s\0' "51:$x"
        echo "err:$x" >&2
        echo "iter:$?:$i"
      done
    done
    trap - ERR
  } || echo "fallback:$?"
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
