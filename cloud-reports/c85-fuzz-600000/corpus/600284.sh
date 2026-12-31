x=b
trap 'echo "EXIT:$?:$x"' EXIT
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      v=$(
        x+=z
        printf '%s ' "67:$?:$x"
        [[ $x = a* ]]
      )
      echo "sub:$?:$v"
      return 3
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} &>out
echo "fd:$?"
cat out
