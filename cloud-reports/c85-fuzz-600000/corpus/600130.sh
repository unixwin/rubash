x=ab
{
  read -r v
  for i in 1 2 3; do
    :
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    printf '<%s>\n' "4:$x:$v"
    (exit 4)
    trap - RETURN
    if (( i > 1 )); then continue; fi
  done
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
