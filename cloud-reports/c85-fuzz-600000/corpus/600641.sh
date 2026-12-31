x=a
for ((i=1;i<=2;i++)); do
  :
  if (( $# == 0 )); then
    {
      x+=z
      printf '<%s>\n' "29:$x:$v"
      :
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  else
    echo "no:$x"
  fi
  if (( i > 1 )); then continue; fi
done
exit "$?"
