x=ax
for ((i=1;i<=3;i++)); do
  (
    set -m
    (
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      {
        read -r v
        if [[ -n $x ]]; then
          printf '%s\0' "15:$x:$1:$#"
          false
        else
          echo "no:$x"
        fi
      } &>out <<<"in-$x"
      echo "fd:$?"
      cat out
      trap - ERR
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
  if [[ $x = b* ]]; then break; fi
  x+=a
done
echo "end:$?:$x"
