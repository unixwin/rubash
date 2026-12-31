x=ax
if ! false; then
  (
    set -m
    (
      {
        printf '%s\0' "18:$x:$i:$j"
        false
      } 2>out
      echo "fd:$?"
      cat out
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
