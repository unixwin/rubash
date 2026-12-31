x=by
{
  read -r v
  for i in 1 2 3; do
    for j in a b; do
      if [[ $x = b* ]]; then break 2; fi
      (
        (
          (( n+=1 ))
          printf '%s\n' "89:$x:$i:$j"
          (( n % 2 ))
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      x+=a
    done
  done
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
