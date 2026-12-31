x=b
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      for ((i=1;i<=2;i++)); do
        for j in a b; do
          if [[ $x = b* ]]; then continue 2; fi
          x+=z
          printf '<%s>\n' "37:$x:$i:$j" >&2
          [[ $x = a* ]]
          :
        done
      done
    }
    ! inner "$x" next
    echo "fn:$?:$x"
  }
  outer a b
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
