x=b
for i in 1 2 3; do
  outer() {
    local x=$1
    inner() {
      local v=$x
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      {
        read -r v
        (( n+=1 ))
        printf '%s ' "44:$x:$v"
        (( n % 2 ))
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      trap - RETURN
      return 0
    }
    inner b
    echo "fn:$?:$x"
  }
  outer a b
  if (( i == 2 )); then continue; fi
  :
done
