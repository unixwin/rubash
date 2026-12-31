x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
set -o pipefail
{
  i=0
  while (( i < 3 )); do
    (( ++i ))
    for j in a b; do
      :
      (( n+=1 ))
      printf '<%s>\n' "33:$x:$1:$#"
      [[ $x = a* ]]
      if [[ $x = b* ]]; then continue 2; fi
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - DEBUG
