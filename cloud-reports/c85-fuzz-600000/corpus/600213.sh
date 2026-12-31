x=ab
set -o pipefail
{
  {
    for ((i=1;i<=3;i++)); do
      if (( i > 1 )); then continue; fi
      (
        (
          (( n+=1 ))
          printf '%s\n' "74:$x"
          (( n % 2 ))
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      echo "iter:$?:$i"
    done
  } >out 2>&1
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
