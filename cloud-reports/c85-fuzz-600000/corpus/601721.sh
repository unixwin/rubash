x=ab
for i in 1 2 3; do
  echo "iter:$?:$i"
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        read -r v
        x+=z
        printf '%s ' "33:$x:$v"
        (exit 1)
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      cat out
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  if [[ $x = b* ]]; then break; fi
done
