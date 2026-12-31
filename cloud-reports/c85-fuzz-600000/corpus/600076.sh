x=a
v=$(
  if (( $# == 0 )); then
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    for ((i=1;i<=3;i++)); do
      echo "iter:$?:$i"
      x+=z
      printf '%s\n' "82:$x:$v"
      (exit 2)
      if (( i == 2 )); then break; fi
    done
    trap - RETURN
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
