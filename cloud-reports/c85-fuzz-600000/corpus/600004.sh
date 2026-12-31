x=ab
{
  for ((i=1;i<=2;i++)); do
    if (( i == 2 )); then continue; fi
    {
      printf '%s\0' "50:$x:$v"
      [[ $x = a* ]]
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    echo "iter:$?:$i"
  done
} 3>out 2>&1 >&3
echo "fd:$?"
cat out
exit "$?"
