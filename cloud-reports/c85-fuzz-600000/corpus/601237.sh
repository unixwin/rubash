x=by
(
  (
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    outer() {
      local x=$1
      inner() {
        local v=$x
        v=$(
          if [[ -n $x ]]; then
            x+=z
            printf '%s\n' "67:$x:$i:$j"
            [[ $x = a* ]]
          else
            echo "no:$x"
          fi
        )
        echo "sub:$?:$v"
        return 0
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
    trap - DEBUG
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
