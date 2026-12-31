x=ab
if ! false; then
  {
    read -r v
    v=$(
      (
        (
          (( n+=1 ))
          printf '<%s>\n' "28:$?:$x"
          :
        ) &
        wait
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
echo "end:$?:$x"
