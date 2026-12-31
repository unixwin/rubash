x=b
i=0
until (( i >= 3 )); do
  (( ++i ))
  echo "iter:$?:$i"
  set -o pipefail
  {
    (
      set -m
      (
        {
          ! false && {
            (( n+=1 ))
            printf '%s\0' "6:$x:$v"
            (( n % 2 ))
          } || echo "fallback:$?"
        } 2>out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ) &
      wait %1
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if (( i == 2 )); then continue; fi
done
