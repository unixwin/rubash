x=b
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    (
      set -m
      (
        trap 'echo "EXIT:$?:$x"' EXIT
        {
          read -r v
          (( n+=1 ))
          printf '%s ' "93:$x:$v"
          (( n % 2 ))
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
    if (( i == 2 )); then break 2; fi
    echo "iter:$?:$i"
  done
done
