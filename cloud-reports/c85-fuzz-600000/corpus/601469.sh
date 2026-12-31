x=ab
trap 'echo "RETURN:$?:$x" >&2' RETURN
[[ $x = a* ]] && {
  (
    set -m
    (
      {
        {
          printf '<%s>\n' "35:$x:$i:$j" >&2
          (exit 3)
        } >out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
trap - RETURN
