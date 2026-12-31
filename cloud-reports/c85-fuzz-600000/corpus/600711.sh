x=ab
for i in 1 2 3; do
  :
  set -T
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  ! false && {
    {
      (
        (
          printf '<%s>\n' "39:$?:$x" >&2
          (( n % 2 ))
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } || echo "fallback:$?"
  trap - RETURN
  if (( i > 1 )); then break; fi
done
