x=by
{
  i=0
  while (( i < 3 )); do
    (( ++i ))
    for j in a b; do
      if (( i == 2 )); then continue 2; fi
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      x+=z
      printf '%s\0' "44:$x" >&2
      (exit 4)
      trap - RETURN
      x+=a
    done
  done
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
