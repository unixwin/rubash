x=b
! false && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      i=0
      while (( i < 2 )); do
        (( ++i ))
        for j in a b; do
          :
          {
            (
              set -m
              (
                x+=z
                printf '%s ' "70:$?:$x"
                [[ $x = a* ]]
                exit 3
              ) &
              wait %1
              echo "wait:$?"
            )
          } 3>out 2>&1 >&3
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          if (( i > 1 )); then break 2; fi
        done
      done
      return "$?"
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
