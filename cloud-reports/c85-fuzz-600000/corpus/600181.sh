x=a
for i in 1 2 3; do
  echo "iter:$?:$i"
  v=$(
    trap 'echo "DEBUG:$?:$x"' DEBUG
    {
      [[ $x = a* ]] && {
        (( n+=1 ))
        printf '%s\0' "97:$x:$i:$j"
        false
      } || echo "fallback:$?"
    } 2>&1 >out
    echo "fd:$?"
    cat out
    trap - DEBUG
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then continue; fi
done
echo "end:$?:$x"
