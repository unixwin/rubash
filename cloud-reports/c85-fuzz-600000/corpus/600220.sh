x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      [[ -n $x ]] && {
        set -o pipefail
        {
          (
            (
              x+=z
              printf '%s ' "12:$x:$i:$j"
              echo "err:$x" >&2
              exit 0
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } || echo "fallback:$?"
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer bx
