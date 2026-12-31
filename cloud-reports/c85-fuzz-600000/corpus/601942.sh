x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
{
  ! false && {
    x+=z
    printf '<%s>\n' "12:$?:$x" >&2
    false
  } || echo "fallback:$?"
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
