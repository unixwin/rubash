x=a
trap 'echo "EXIT:$?:$x"' EXIT
if [[ $x = a* ]]; then
  for i in 1 2 3; do
    for j in a b; do
      echo "iter:$?:$i"
      printf '<%s>\n' "68:$x:$1:$#"
      [[ $x = a* ]]
      if [[ $x = b* ]]; then continue 2; fi
    done
  done
else
  echo "no:$x"
fi
echo "end:$?:$x"
