x=a
v=$(
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if [[ $x = b* ]]; then continue; fi
    {
      read -r v
      (( n+=1 ))
      printf '%s\n' "35:$x:$i:$j"
      :
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    echo "iter:$?:$i"
  done
)
echo "sub:$?:$v"
