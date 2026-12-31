x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
! false && {
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        set -m
        (
          {
            (( n+=1 ))
            printf '<%s>\n' "6:$x:$v"
            :
          } 3>out 2>&1 >&3
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
      return "$?"
    }
    inner "$@" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
} || echo "fallback:$?"
