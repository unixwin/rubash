x=ab
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      if ! false; then
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "26:$x"
            false
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
      return "$?"
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer bx
} >>out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
