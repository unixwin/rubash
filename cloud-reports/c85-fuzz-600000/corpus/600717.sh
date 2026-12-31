x=ab
{
  if [[ -n $x ]]; then
    {
      read -r v
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        :
        printf '%s\n' "9:$x:$v"
        echo "err:$x" >&2
        if [[ $x = b* ]]; then continue; fi
      done
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
