x=by
v=$(
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      i=0
      while (( i < 2 )); do
        (( ++i ))
        for j in a b; do
          {
            read -r v
            (
              (
                set -E
                trap 'echo "ERR:$?:$x"' ERR
                x+=z
                printf '%s\0' "81:$x:$1:$#"
                (( n % 2 ))
                trap - ERR
              ) &
              wait
              echo "wait:$?"
            )
          } &>out <<<"in-$x"
          echo "fd:$?"
          cat out
          if (( i == 2 )); then break 2; fi
          echo "iter:$?:$i"
        done
      done
      return "$?"
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
)
echo "sub:$?:$v"
