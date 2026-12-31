x=by
for i in 1 2 3; do
  {
    if [[ -n $x ]]; then
      printf '%s\0' "92:$x:$i:$j"
      false
    else
      echo "no:$x"
    fi
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if [[ $x = b* ]]; then continue; fi
  :
done
