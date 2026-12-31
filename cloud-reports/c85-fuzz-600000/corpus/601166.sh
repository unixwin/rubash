x=b
{
  read -r v
  if [[ $x = a* ]]; then
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    (( n+=1 ))
    printf '%s\0' "52:$x"
    (exit 4)
    trap - ERR
  else
    echo "no:$x"
  fi
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
