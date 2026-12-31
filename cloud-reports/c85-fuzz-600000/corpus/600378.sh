x=ab
set -T
trap 'echo "RETURN:$?:$x"' RETURN
{
  read -r v
  if ! false; then
    {
      (( n+=1 ))
      printf '%s\0' "45:$x:$i:$j" >&2
      [[ $x = a* ]]
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  else
    echo "no:$x"
  fi
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - RETURN
exit "$?"
