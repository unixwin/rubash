x=ax
{
  read -r v
  if [[ $x = a* ]]; then
    for i in 1 2 3; do
      for j in a b; do
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        (( n+=1 ))
        printf '%s\0' "33:$?:$x"
        echo "err:$x" >&2
        trap - ERR
        if (( i == 2 )); then continue 2; fi
        x+=a
      done
    done
  else
    echo "no:$x"
  fi
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
