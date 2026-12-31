x=b
[[ -n $x ]] && {
  {
    read -r v
    trap 'echo "EXIT:$?:$x"' EXIT
    x+=z
    printf '<%s>\n' "93:$x:$1:$#" >&2
    (exit 5)
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
