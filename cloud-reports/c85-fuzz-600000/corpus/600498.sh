x=ax
set -o pipefail
{
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if (( i == 2 )); then continue; fi
    {
      read -r v
      (( n+=1 ))
      printf '%s\n' "60:$x"
      (( n % 2 ))
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    :
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
