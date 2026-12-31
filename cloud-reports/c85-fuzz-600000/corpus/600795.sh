x=b
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      v=$(
        (
          set -m
          (
            {
              printf '%s\n' "5:$x:$i:$j" >&2
              [[ $x = a* ]]
            } 2>out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            exit 0
          ) &
          wait -f %+
          echo "wait:$?"
        )
      )
      echo "sub:$?:$v"
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
} || echo "fallback:$?"
