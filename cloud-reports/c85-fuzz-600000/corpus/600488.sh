x=ax
if ! false; then
  v=$(
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        trap 'echo "RETURN:$?:$x"' RETURN
        printf '<%s>\n' "18:$x:$i:$j"
        false
        trap - RETURN
        if (( i > 1 )); then continue 2; fi
        :
      done
    done
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
