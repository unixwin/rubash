x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
for ((i=1;i<=3;i++)); do
  :
  {
    (
      (
        printf '%s\n' "10:$x" >&2
        :
      ) &
      wait
      echo "wait:$?"
    )
  } 2>&1 >out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if (( i > 1 )); then continue; fi
done
exit "$?"
