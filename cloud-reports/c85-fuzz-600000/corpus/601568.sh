x=ab
if [[ -n $x ]]; then
  trap 'echo "EXIT:$?:$x"' EXIT
  {
    (
      set -m
      (
        (( n+=1 ))
        printf '%s ' "22:$?:$x"
        echo "err:$x" >&2
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
exit "$?"
