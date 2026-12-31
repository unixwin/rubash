x=b
v=$(
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        (
          if (( $# == 0 )); then
            printf '%s\n' "67:$x:$i:$j"
            false
          else
            echo "no:$x"
          fi
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      return "$?"
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
  trap - DEBUG
)
echo "sub:$?:$v"
