x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      (
        (
          x+=z
          printf '%s\0' "15:$x:$v"
          false
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } >>out 2>&1
    echo "fd:$?"
    cat out
    return 0
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
