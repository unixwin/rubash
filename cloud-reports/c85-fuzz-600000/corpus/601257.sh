x=b
set -o pipefail
{
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      (
        set -m
        (
          (( n+=1 ))
          printf '<%s>\n' "38:$x:$v"
          [[ $x = a* ]]
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      if (( i > 1 )); then break 2; fi
      :
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
