x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        (
          {
            x+=z
            printf '<%s>\n' "48:$?:$x"
            :
          } >>out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      return 0
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer bx
} || echo "fallback:$?"
trap - DEBUG
echo "end:$?:$x"
