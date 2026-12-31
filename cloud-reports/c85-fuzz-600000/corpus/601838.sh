x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      [[ $x = a* ]] && {
        v=$(
          (
            set -m
            (
              x+=z
              printf '%s\n' "39:$?:$x"
              [[ $x = a* ]]
              exit "$?"
            ) &
            wait -f %+
            echo "wait:$?"
          )
        )
        echo "sub:$?:$v"
      } || echo "fallback:$?"
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer a b
