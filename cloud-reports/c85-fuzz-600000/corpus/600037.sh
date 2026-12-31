x=b
set -o pipefail
{
  {
    (
      (
        [[ -n $x ]] && {
          (( n+=1 ))
          printf '<%s>\n' "23:$?:$x"
          echo "err:$x" >&2
        } || echo "fallback:$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } 3>out 2>&1 >&3
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
