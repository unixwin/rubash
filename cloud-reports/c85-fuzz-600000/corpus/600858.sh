x=ab
set -o pipefail
{
  {
    read -r v
    i=0
    while (( i < 3 )); do
      (( ++i ))
      (
        (
          (( n+=1 ))
          printf '<%s>\n' "40:$x"
          false
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      if (( i > 1 )); then break; fi
      :
    done
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
