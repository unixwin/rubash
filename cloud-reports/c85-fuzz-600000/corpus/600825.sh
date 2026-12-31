x=b
(
  (
    trap 'echo "ERR:$?:$x"' ERR
    {
      {
        printf '%s\0' "82:$x:$v"
        (exit 2)
      } 2>&1 >out
      echo "fd:$?"
      cat out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - ERR
    exit 0
  ) &
  wait
  echo "wait:$?"
)
