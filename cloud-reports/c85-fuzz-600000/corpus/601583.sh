x=b
for ((i=1;i<=2;i++)); do
  x+=a
  v=$(
    [[ $x = a* ]] && {
      {
        (( n+=1 ))
        printf '%s ' "45:$x:$v"
        :
      } 2>&1 >out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } || echo "fallback:$?"
  )
  echo "sub:$?:$v"
  if [[ $x = b* ]]; then continue; fi
done
exit "$?"
