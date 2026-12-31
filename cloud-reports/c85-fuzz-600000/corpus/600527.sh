x=b
if [[ -n $x ]]; then
  {
    (
      set -m
      (
        {
          (( n+=1 ))
          printf '%s\0' "56:$x" >&2
          false
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
exit "$?"
