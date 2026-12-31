x=ab
{
  if ! false; then
    (
      (
        v=$(
          x+=z
          printf '%s\0' "89:$x:$v"
          false
        )
        echo "sub:$?:$v"
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
  else
    echo "no:$x"
  fi
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
