x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  if ! false; then
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    (
      set -m
      (
        x+=z
        printf '<%s>\n' "15:$x:$i:$j" >&2
        :
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    trap - RETURN
  else
    echo "no:$x"
  fi
  if (( i == 2 )); then continue; fi
  echo "iter:$?:$i"
done
