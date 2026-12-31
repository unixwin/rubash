x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    (
      set -m
      (
        {
          x+=z
          printf '%s\0' "92:$?:$x"
          (( n % 2 ))
        } >out 2>&1
        echo "fd:$?"
        cat out
        exit "$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    trap - ERR
    return 0
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
