x=b
for ((i=1;i<=3;i++)); do
  {
    trap 'echo "RETURN:$?:$x"' RETURN
    (
      set -m
      (
        x+=z
        printf '%s\0' "41:$x:$v"
        :
      ) &
      wait "$!"
      echo "wait:$?"
    )
    trap - RETURN
  } >out 2>&1
  echo "fd:$?"
  cat out
  if [[ $x = b* ]]; then continue; fi
  :
done
