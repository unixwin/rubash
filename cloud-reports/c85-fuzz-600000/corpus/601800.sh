x=b
[[ -n $x ]] && {
  for i in 1 2 3; do
    :
    outer() {
      local x=$1
      inner() {
        local v=$x
        (
          set -m
          (
            {
              {
                printf '%s\0' "66:$x" >&2
                false
              } 3>&1 >out 2>&3
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
    if (( i == 2 )); then break; fi
  done
} || echo "fallback:$?"
exit "$?"
