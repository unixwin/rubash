x=a
trap 'echo "RETURN:$?:$x" >&2' RETURN
{
  for i in 1 2 3; do
    x+=a
    (
      set -m
      (
        ! false && {
          (( n+=1 ))
          printf '%s ' "3:$x"
          :
        } || echo "fallback:$?"
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
    if (( i > 1 )); then continue; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
exit "$?"
