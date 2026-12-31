x=by
v=$(
  (
    set -m
    (
      trap 'echo "ERR:$?:$x"' ERR
      {
        ! false && {
          x+=z
          printf '%s\n' "63:$?:$x"
          :
        } || echo "fallback:$?"
      } >out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - ERR
      exit "$?"
    ) &
    wait %1
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
