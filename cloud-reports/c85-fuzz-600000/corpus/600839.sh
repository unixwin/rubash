x=ab
{
  v=$(
    [[ -n $x ]] && {
      printf '<%s>\n' "51:$?:$x" >&2
      (exit 3)
    } || echo "fallback:$?"
  )
  echo "sub:$?:$v"
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
