x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    (( $# == 0 )) && {
      (
        set -m
        (
          {
            trap 'echo "ERR:$?:$x" >&2' ERR
            printf '<%s>\n' "1:$?:$x"
            echo "err:$x" >&2
            trap - ERR
          } 3>out 2>&1 >&3
          echo "fd:$?"
          cat out
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } || echo "fallback:$?"
    return 3
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
