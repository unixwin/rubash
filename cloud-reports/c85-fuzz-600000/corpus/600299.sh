x=by
[[ -n $x ]] && {
  {
    set -o pipefail
    {
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local v=$x
              printf '%s\0' "18:$?:$x"
              echo "err:$x" >&2
              return 0
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer bx
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
