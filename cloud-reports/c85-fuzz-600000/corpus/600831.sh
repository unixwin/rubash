x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  x+=a
  {
    if (( $# == 0 )); then
      x+=z
      printf '%s ' "23:$x:$i:$j"
      (exit 7)
    else
      echo "no:$x"
    fi
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if (( i == 2 )); then continue; fi
done
echo "end:$?:$x"
