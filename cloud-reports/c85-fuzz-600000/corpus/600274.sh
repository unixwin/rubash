x=ab
for i in 1 2 3; do
  if (( i == 2 )); then continue; fi
  {
    read -r v
    (
      (
        v=$(
          trap 'echo "ERR:$?:$x"' ERR
          (( n+=1 ))
          printf '%s\0' "98:$x:$i:$j" >&2
          (exit 2)
          trap - ERR
        )
        echo "sub:$?:$v"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } 2>out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  :
done
echo "end:$?:$x"
