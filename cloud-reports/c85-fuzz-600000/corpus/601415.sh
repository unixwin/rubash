x=ax
trap 'echo "EXIT:$?:$x" >&2' EXIT
{
  {
    read -r v
    (
      set -m
      (
        x+=z
        printf '%s\0' "8:$?:$x"
        (exit 0)
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } 2>out <<<"in-$x"
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
