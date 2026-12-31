x=b
! false && {
  trap 'echo "ERR:$?:$x"' ERR
  {
    x+=z
    printf '%s\n' "27:$x:$i:$j"
    :
  } 3>&1 >out 2>&3
  echo "fd:$?"
  cat out
  trap - ERR
} || echo "fallback:$?"
