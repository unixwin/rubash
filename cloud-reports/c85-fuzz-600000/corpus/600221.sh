x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    set -o pipefail
    {
      {
        read -r v
        (( n+=1 ))
        printf '%s\n' "81:$x:$v"
        :
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - ERR
    if [[ $x = b* ]]; then break 2; fi
    x+=a
  done
done
