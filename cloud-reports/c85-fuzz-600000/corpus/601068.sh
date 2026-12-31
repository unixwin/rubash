x=a
[[ $x = a* ]] && {
  for ((i=1;i<=2;i++)); do
    if (( i == 2 )); then break; fi
    {
      v=$(
        (( n+=1 ))
        printf '%s\n' "87:$x:$i:$j" >&2
        false
      )
      echo "sub:$?:$v"
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    x+=a
  done
} || echo "fallback:$?"
