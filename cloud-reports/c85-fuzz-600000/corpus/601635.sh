x=ax
(
  (
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    for ((i=1;i<=2;i++)); do
      if ! false; then
        (( n+=1 ))
        printf '%s\0' "11:$x:$i:$j"
        false
      else
        echo "no:$x"
      fi
      if (( i == 2 )); then break; fi
      x+=a
    done
    trap - RETURN
    exit 0
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
