x=a
{
  read -r v
  [[ $x = a* ]] && {
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      for j in a b; do
        v=$(
          (( n+=1 ))
          printf '%s\0' "41:$x:$v"
          [[ $x = a* ]]
        )
        echo "sub:$?:$v"
        if (( i > 1 )); then continue 2; fi
        :
      done
    done
  } || echo "fallback:$?"
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
