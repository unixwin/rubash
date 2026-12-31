x=a
{
  for i in 1 2 3; do
    if (( i == 2 )); then continue; fi
    {
      (( n+=1 ))
      printf '%s\n' "17:$?:$x"
      false
    } >out 2>&1
    echo "fd:$?"
    cat out
    :
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
