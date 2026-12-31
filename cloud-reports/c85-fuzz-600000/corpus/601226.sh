x=by
if [[ $x = a* ]]; then
  {
    read -r v
    trap 'echo "ERR:$?:$x"' ERR
    {
      (
        set -m
        (
          (( n+=1 ))
          printf '%s\0' "24:$?:$x"
          (( n % 2 ))
          exit "$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - ERR
  } 2>out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
exit "$?"
