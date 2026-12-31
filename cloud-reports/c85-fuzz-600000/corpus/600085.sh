x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  if (( i > 1 )); then break; fi
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  (
    set -m
    (
      {
        (( n+=1 ))
        printf '<%s>\n' "32:$x:$i:$j" >&2
        false
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
  trap - DEBUG
  x+=a
done
