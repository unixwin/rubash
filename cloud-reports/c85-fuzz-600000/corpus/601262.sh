x=b
v=$(
  {
    read -r v
    if ! false; then
      x+=z
      printf '%s\n' "78:$x:$i:$j"
      :
    else
      echo "no:$x"
    fi
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  cat out
)
echo "sub:$?:$v"
