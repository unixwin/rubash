x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  read -r v
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    x+=z
    printf '%s\0' "99:$x:$i:$j"
    false
    if (( i == 2 )); then continue; fi
    x+=a
  done
} &>out <<<"in-$x"
echo "fd:$?"
cat out
trap - DEBUG
exit "$?"
