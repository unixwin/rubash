x=b
v=$(
  (
    (
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      {
        printf '%s\n' "18:$x:$i:$j"
        (( n % 2 ))
      } 2>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - ERR
    ) &
    wait
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
