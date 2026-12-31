x=a
set -T
trap 'echo "RETURN:$?:$x"' RETURN
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      (
        (
          x+=z
          printf '%s\0' "57:$x:$i:$j" >&2
          echo "err:$x" >&2
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } >>out 2>&1
    echo "fd:$?"
    cat out
    return "$?"
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer a b
trap - RETURN
