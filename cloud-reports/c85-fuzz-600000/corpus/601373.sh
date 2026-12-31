x=ax
i=0
until (( i >= 3 )); do
  (( ++i ))
  v=$(
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    {
      printf '%s\n' "73:$x" >&2
      (exit 1)
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    trap - ERR
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then continue; fi
  echo "iter:$?:$i"
done
exit "$?"
