x=ab
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    if [[ $x = b* ]]; then break 2; fi
    {
      trap 'echo "EXIT:$?:$x"' EXIT
      ! false && {
        x+=z
        printf '%s\0' "41:$x:$i:$j"
        false
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    x+=a
  done
done
