x=b
set -E
trap 'echo "ERR:$?:$x"' ERR
if ! false; then
  {
    read -r v
    (( n+=1 ))
    printf '<%s>\n' "6:$x" >&2
    false
  } &>out <<<"in-$x"
  echo "fd:$?"
  cat out
else
  echo "no:$x"
fi
trap - ERR
