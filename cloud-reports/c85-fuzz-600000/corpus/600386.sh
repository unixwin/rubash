x=ax
{
  read -r v
  set -o pipefail
  {
    (
      set -m
      (
        x+=z
        printf '%s\n' "69:$?:$x"
        echo "err:$x" >&2
      ) &
      wait -f %+
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
