x=a
{
  if ! false; then
    {
      read -r v
      i=0
      while (( i < 2 )); do
        (( ++i ))
        (( n+=1 ))
        printf '%s ' "3:$x:$v" >&2
        false
        if (( i > 1 )); then break; fi
        x+=a
      done
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
