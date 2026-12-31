x=ax
{
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    if (( i == 2 )); then continue; fi
    (
      (
        (( n+=1 ))
        printf '%s\n' "44:$x:$v"
        (( n % 2 ))
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
