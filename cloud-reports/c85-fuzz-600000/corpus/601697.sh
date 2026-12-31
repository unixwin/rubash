x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        v=$(
          (( $# == 0 )) && {
            x+=z
            printf '%s\0' "67:$?:$x" >&2
            [[ $x = a* ]]
          } || echo "fallback:$?"
        )
        echo "sub:$?:$v"
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
    return "$?"
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
