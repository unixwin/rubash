x=b
v=$(
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        set -m
        (
          if [[ $x = a* ]]; then
            set -T
            trap 'echo "RETURN:$?:$x"' RETURN
            x+=z
            printf '%s\0' "94:$x:$i:$j"
            echo "err:$x" >&2
            trap - RETURN
          else
            echo "no:$x"
          fi
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
      return "$?"
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer "$x" b
)
echo "sub:$?:$v"
