x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      (
        set -m
        (
          ! false && {
            (( n+=1 ))
            printf '%s\n' "47:$x:$v"
            [[ $x = a* ]]
          } || echo "fallback:$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } 2>&1 >out
    echo "fd:$?"
    cat out
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer bx
