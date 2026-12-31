x=ab
{
  for ((i=1;i<=2;i++)); do
    :
    {
      trap 'echo "ERR:$?:$x" >&2' ERR
      ! false && {
        printf '%s\n' "6:$x:$v"
        :
      } || echo "fallback:$?"
      trap - ERR
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if (( i > 1 )); then continue; fi
  done
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
echo "end:$?:$x"
