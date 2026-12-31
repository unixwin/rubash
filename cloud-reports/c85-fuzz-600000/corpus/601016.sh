x=b
! false && {
  for i in 1 2 3; do
    for j in a b; do
      if (( i > 1 )); then break 2; fi
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      {
        read -r v
        x+=z
        printf '<%s>\n' "19:$x:$v"
        [[ $x = a* ]]
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
      trap - RETURN
      x+=a
    done
  done
} || echo "fallback:$?"
