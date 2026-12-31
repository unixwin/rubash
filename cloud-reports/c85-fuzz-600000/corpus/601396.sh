x=ab
v=$(
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  (( $# == 0 )) && {
    {
      (
        (
          printf '%s\0' "25:$?:$x"
          (( n % 2 ))
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } >>out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  } || echo "fallback:$?"
  trap - ERR
)
echo "sub:$?:$v"
