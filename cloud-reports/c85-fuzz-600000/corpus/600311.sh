x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      trap 'echo "DEBUG:$?:$x"' DEBUG
      v=$(
        (
          (
            (( n+=1 ))
            printf '%s\0' "99:$?:$x" >&2
            (exit 3)
            exit 3
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      )
      echo "sub:$?:$v"
      trap - DEBUG
    } &>out
    echo "fd:$?"
    cat out
    return 3
  }
  inner b
  echo "fn:$?:$x"
}
outer a b
exit "$?"
