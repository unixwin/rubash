x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      (
        (
          set -o pipefail
          {
            (( n+=1 ))
            printf '%s\0' "25:$x"
            :
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    } 2>out
    echo "fd:$?"
    cat out
    return 0
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
