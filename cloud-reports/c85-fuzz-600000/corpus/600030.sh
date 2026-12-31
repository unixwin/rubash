x=ab
{
  v=$(
    trap 'echo "DEBUG:$?:$x"' DEBUG
    (
      set -m
      (
        if [[ $x = a* ]]; then
          x+=z
          printf '%s\0' "4:$x:$1:$#"
          (exit 4)
        else
          echo "no:$x"
        fi
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
    trap - DEBUG
  )
  echo "sub:$?:$v"
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
