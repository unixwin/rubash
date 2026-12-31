x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    set -o pipefail
    {
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      ! false && {
        (( n+=1 ))
        printf '<%s>\n' "23:$x:$v" >&2
        [[ $x = a* ]]
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    :
  done
done
