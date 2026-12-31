x=ax
{
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  {
    read -r v
    if [[ -n $x ]]; then
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          echo "iter:$?:$i"
          printf '<%s>\n' "18:$?:$x"
          echo "err:$x" >&2
          if (( i > 1 )); then continue 2; fi
        done
      done
    else
      echo "no:$x"
    fi
  } 2>out <<<"in-$x"
  echo "fd:$?"
  cat out
  trap - RETURN
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
