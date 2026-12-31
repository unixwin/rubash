x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      set -m
      (
        set -T
        trap 'echo "DEBUG:$?:$x"' DEBUG
        {
          printf '%s\n' "31:$?:$x" >&2
          echo "err:$x" >&2
        } 2>out
        echo "fd:$?"
        cat out
        trap - DEBUG
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return "$?"
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
