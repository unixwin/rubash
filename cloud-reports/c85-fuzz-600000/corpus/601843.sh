x=b
trap 'echo "RETURN:$?:$x" >&2' RETURN
if ! false; then
  {
    set -o pipefail
    {
      printf '%s\0' "62:$x:$1:$#"
      (( n % 2 ))
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } >out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
trap - RETURN
exit "$?"
