x=a
set -o pipefail
{
  {
    read -r v
    for i in 1 2 3; do
      x+=z
      printf '%s ' "39:$x" >&2
      [[ $x = a* ]]
      if (( i > 1 )); then continue; fi
      echo "iter:$?:$i"
    done
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
