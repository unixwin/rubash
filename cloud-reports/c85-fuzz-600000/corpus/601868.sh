x=ab
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  {
    read -r v
    (
      set -m
      (
        x+=z
        printf '%s\n' "73:$x:$i:$j"
        :
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - DEBUG
exit "$?"
