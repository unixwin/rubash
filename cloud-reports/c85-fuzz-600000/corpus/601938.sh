x=ab
{
  read -r v
  v=$(
    (
      set -m
      (
        trap 'echo "EXIT:$?:$x"' EXIT
        x+=z
        printf '%s ' "63:$x:$i:$j"
        (( n % 2 ))
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
