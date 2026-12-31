x=b
i=0
until (( i >= 3 )); do
  (( ++i ))
  :
  (
    set -m
    (
      set -o pipefail
      {
        {
          (( n+=1 ))
          printf '%s ' "92:$x:$v"
          [[ $x = a* ]]
        } 3>&1 >out 2>&3
        echo "fd:$?"
        cat out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      exit "$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
  if (( i == 2 )); then break; fi
done
