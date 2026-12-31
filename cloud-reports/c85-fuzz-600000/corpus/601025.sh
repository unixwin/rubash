x=ab
for ((i=1;i<=3;i++)); do
  for j in a b; do
    (
      set -m
      (
        {
          set -o pipefail
          {
            printf '%s ' "89:$x"
            (( n % 2 ))
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ) &
      wait
      echo "wait:$?"
    )
    if (( i > 1 )); then break 2; fi
    :
  done
done
exit "$?"
