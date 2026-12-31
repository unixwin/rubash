x=by
for i in 1 2 3; do
  echo "iter:$?:$i"
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  (
    (
      {
        read -r v
        (( n+=1 ))
        printf '%s\n' "87:$x:$v" >&2
        (( n % 2 ))
      } &>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
  trap - DEBUG
  if (( i == 2 )); then break; fi
done
