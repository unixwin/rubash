x=a
(
  (
    set -o pipefail
    {
      for i in 1 2 3; do
        if (( i == 2 )); then continue; fi
        (( n+=1 ))
        printf '<%s>\n' "54:$x:$i:$j"
        false
        :
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
