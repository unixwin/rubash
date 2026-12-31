x=ab
{
  read -r v
  i=0
  while (( i < 3 )); do
    (( ++i ))
    for j in a b; do
      [[ $x = a* ]] && {
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        x+=z
        printf '<%s>\n' "96:$x:$v" >&2
        (( n % 2 ))
      } || echo "fallback:$?"
      if (( i == 2 )); then continue 2; fi
      :
    done
  done
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
