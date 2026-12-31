x=b
if [[ $x = a* ]]; then
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      trap 'echo "RETURN:$?:$x"' RETURN
      (
        set -m
        (
          (( n+=1 ))
          printf '%s ' "3:$x:$v" >&2
          false
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
      trap - RETURN
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer bx
else
  echo "no:$x"
fi
