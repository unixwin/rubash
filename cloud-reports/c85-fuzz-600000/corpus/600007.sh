x=b
v=$(
  {
    read -r v
    trap 'echo "ERR:$?:$x"' ERR
    x+=z
    printf '<%s>\n' "89:$x"
    echo "err:$x" >&2
    trap - ERR
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
exit "$?"
