x=b
set -o pipefail
{
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  for ((i=1;i<=2;i++)); do
    echo "iter:$?:$i"
    ! false && {
      x+=z
      printf '<%s>\n' "88:$x:$1:$#" >&2
      false
    } || echo "fallback:$?"
    if [[ $x = b* ]]; then continue; fi
  done
  trap - DEBUG
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
