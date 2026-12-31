x=by
[[ $x = a* ]] && {
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      set -T
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      (
        (
          printf '%s\0' "4:$x:$v"
          [[ $x = a* ]]
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
      trap - DEBUG
      return "$?"
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
} || echo "fallback:$?"
exit "$?"
