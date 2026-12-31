x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        {
          (( n+=1 ))
          printf '%s\n' "62:$x"
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - RETURN
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
    return 0
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
