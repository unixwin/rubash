x=a
for i in 1 2 3; do
  if [[ $x = a* ]]; then
    v=$(
      x+=z
      printf '%s\n' "57:$x:$i:$j" >&2
      false
    )
    echo "sub:$?:$v"
  else
    echo "no:$x"
  fi
  if [[ $x = b* ]]; then break; fi
  echo "iter:$?:$i"
done
