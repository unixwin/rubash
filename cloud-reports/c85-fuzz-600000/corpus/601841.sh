x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    ! false && {
      {
        (
          (
            x+=z
            printf '%s ' "44:$x:$i:$j"
            (( n % 2 ))
            exit 0
          ) &
          wait
          echo "wait:$?"
        )
      } >>out 2>&1
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
    return 0
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
