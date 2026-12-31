x=ab
trap 'echo "RETURN:$?:$x" >&2' RETURN
[[ -n $x ]] && {
  (
    (
      {
        printf '%s ' "91:$x"
        echo "err:$x" >&2
      } >out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
} || echo "fallback:$?"
trap - RETURN
