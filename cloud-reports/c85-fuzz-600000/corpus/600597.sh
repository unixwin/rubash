x=b
(
  set -m
  (
    {
      v=$(
        x+=z
        printf '%s ' "94:$x:$i:$j" >&2
        [[ $x = a* ]]
      )
      echo "sub:$?:$v"
    } >out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
