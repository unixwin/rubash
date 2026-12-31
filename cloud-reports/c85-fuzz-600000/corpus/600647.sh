x=ax
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      i=0
      while (( i < 3 )); do
        (( ++i ))
        :
        (
          (
            ! false && {
              x+=z
              printf '<%s>\n' "94:$x"
              (( n % 2 ))
            } || echo "fallback:$?"
            exit 0
          ) &
          wait
          echo "wait:$?"
        )
        if (( i == 2 )); then continue; fi
      done
      return "$?"
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer a b
} >>out 2>&1
echo "fd:$?"
cat out
