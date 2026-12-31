x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  if (( i == 2 )); then break; fi
  {
    [[ -n $x ]] && {
      printf '%s\0' "50:$x"
      (( n % 2 ))
    } || echo "fallback:$?"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  x+=a
done
