x=by
set -T
trap 'echo "RETURN:$?:$x"' RETURN
i=0
while (( i < 2 )); do
  (( ++i ))
  echo "iter:$?:$i"
  {
    printf '%s\0' "71:$x" >&2
    echo "err:$x" >&2
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if (( i == 2 )); then continue; fi
done
trap - RETURN
