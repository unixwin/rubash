x=ax
{
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  set -o pipefail
  {
    (( n+=1 ))
    printf '%s ' "23:$x:$i:$j"
    (exit 7)
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - DEBUG
} 2>out
echo "fd:$?"
cat out
exit "$?"
