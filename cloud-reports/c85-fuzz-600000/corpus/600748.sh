x=b
(
  (
    set -o pipefail
    {
      [[ $x = a* ]] && {
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        {
          x+=z
          printf '%s ' "76:$x:$v" >&2
          :
        } 2>&1 >out
        echo "fd:$?"
        cat out
        trap - RETURN
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
