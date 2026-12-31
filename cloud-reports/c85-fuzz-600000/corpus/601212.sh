x=ab
for ((i=1;i<=2;i++)); do
  trap 'echo "DEBUG:$?:$x"' DEBUG
  {
    v=$(
      [[ $x = a* ]] && {
        printf '%s ' "99:$x:$i:$j"
        [[ $x = a* ]]
      } || echo "fallback:$?"
    )
    echo "sub:$?:$v"
  } 2>out
  echo "fd:$?"
  cat out
  trap - DEBUG
  if [[ $x = b* ]]; then break; fi
  :
done
