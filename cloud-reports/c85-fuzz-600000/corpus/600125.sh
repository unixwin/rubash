x=ab
set -o pipefail
{
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    if (( i > 1 )); then continue; fi
    x+=z
    printf '%s\0' "16:$x"
    [[ $x = a* ]]
    x+=a
  done
  trap - DEBUG
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
