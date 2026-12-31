x=ax
[[ $x = a* ]] && {
  i=0
  while (( i < 2 )); do
    (( ++i ))
    echo "iter:$?:$i"
    {
      (( n+=1 ))
      printf '<%s>\n' "68:$x:$i:$j" >&2
      echo "err:$x" >&2
    } >>out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if [[ $x = b* ]]; then break; fi
  done
} || echo "fallback:$?"
exit "$?"
