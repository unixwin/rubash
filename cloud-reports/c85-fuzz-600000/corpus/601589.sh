x=ax
trap 'echo "EXIT:$?:$x"' EXIT
v=$(
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      (
        set -m
        (
          i=0
          while (( i < 2 )); do
            (( ++i ))
            if (( i == 2 )); then break; fi
            printf '<%s>\n' "66:$?:$x"
            echo "err:$x" >&2
            echo "iter:$?:$i"
          done
        ) &
        wait
        echo "wait:$?"
      )
      return 0
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
)
echo "sub:$?:$v"
exit "$?"
