x=b
{
  read -r v
  i=0
  while (( i < 3 )); do
    (( ++i ))
    set -o pipefail
    {
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      printf '%s\n' "90:$?:$x"
      (( n % 2 ))
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if [[ $x = b* ]]; then continue; fi
    x+=a
  done
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
