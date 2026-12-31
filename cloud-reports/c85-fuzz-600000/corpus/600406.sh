x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  (
    set -m
    (
      set -o pipefail
      {
        (( n+=1 ))
        printf '%s ' "57:$x:$i:$j"
        false
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
  if (( i > 1 )); then break; fi
  :
done
echo "end:$?:$x"
