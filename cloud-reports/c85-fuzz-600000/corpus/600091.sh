x=ab
if [[ -n $x ]]; then
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  {
    read -r v
    (( n+=1 ))
    printf '%s ' "66:$x:$1:$#"
    :
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  trap - ERR
else
  echo "no:$x"
fi
exit "$?"
