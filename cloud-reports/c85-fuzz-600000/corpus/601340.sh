x=ax
trap 'echo "EXIT:$?:$x"' EXIT
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      (( n+=1 ))
      printf '%s\n' "53:$x:$v"
      [[ $x = a* ]]
      return 0
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
