x=a
v=$(
  {
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    [[ -n $x ]] && {
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '%s ' "66:$x:$1:$#"
              (exit 2)
            }
            inner a "$x"
            echo "fn:$?:$x"
          }
          outer bx
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
    } || echo "fallback:$?"
    trap - RETURN
  } >>out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
