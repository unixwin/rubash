x=ab
v=$(
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      {
        (( n+=1 ))
        printf '%s ' "90:$x:$v"
        false
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      if (( i == 2 )); then continue 2; fi
      x+=a
    done
  done
)
echo "sub:$?:$v"
exit "$?"
