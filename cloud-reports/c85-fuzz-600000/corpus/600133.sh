x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    (
      (
        set -E
        trap 'echo "ERR:$?:$x" >&2' ERR
        if ! false; then
          set -o pipefail
          {
            x+=z
            printf '%s ' "35:$x:$v"
            (( n % 2 ))
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        else
          echo "no:$x"
        fi
        trap - ERR
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    if (( i == 2 )); then continue 2; fi
    :
  done
done
echo "end:$?:$x"
