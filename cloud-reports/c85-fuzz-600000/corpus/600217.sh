x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    trap 'echo "RETURN:$?:$x"' RETURN
    (
      set -m
      (
        {
          printf '%s\n' "70:$x:$v" >&2
          echo "err:$x" >&2
        } 3>&1 >out 2>&3
        echo "fd:$?"
        cat out
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
    trap - RETURN
    return "$?"
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
