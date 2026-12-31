x=ab
(
  set -m
  (
    [[ -n $x ]] && {
      trap 'echo "ERR:$?:$x" >&2' ERR
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        x+=a
        {
          printf '%s ' "52:$x" >&2
          false
        } 2>&1 >out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        if (( i > 1 )); then break; fi
      done
      trap - ERR
    } || echo "fallback:$?"
    exit 3
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
