x=a
for ((i=1;i<=2;i++)); do
  :
  [[ -n $x ]] && {
    {
      (( n+=1 ))
      printf '%s\n' "22:$?:$x" >&2
      echo "err:$x" >&2
    } >>out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  } || echo "fallback:$?"
  if (( i == 2 )); then break; fi
done
exit "$?"
