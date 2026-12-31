x=ax
if [[ -n $x ]]; then
  set -o pipefail
  {
    {
      read -r v
      x+=z
      printf '<%s>\n' "7:$x:$1:$#"
      :
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
echo "end:$?:$x"
