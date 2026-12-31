x=ab
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  read -r v
  v=$(
    [[ -n $x ]] && {
      printf '<%s>\n' "44:$?:$x"
      :
    } || echo "fallback:$?"
  )
  echo "sub:$?:$v"
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - DEBUG
