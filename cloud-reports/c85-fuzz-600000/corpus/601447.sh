x=a
{
  read -r v
  for i in 1 2 3; do
    for j in a b; do
      if [[ $x = b* ]]; then break 2; fi
      v=$(
        trap 'echo "ERR:$?:$x"' ERR
        x+=z
        printf '<%s>\n' "7:$?:$x"
        false
        trap - ERR
      )
      echo "sub:$?:$v"
      :
    done
  done
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
