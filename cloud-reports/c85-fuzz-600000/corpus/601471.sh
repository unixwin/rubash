x=ax
{
  if [[ -n $x ]]; then
    {
      read -r v
      (( n+=1 ))
      printf '%s ' "36:$x:$i:$j"
      echo "err:$x" >&2
    } 2>out <<<"in-$x"
    echo "fd:$?"
    cat out
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
