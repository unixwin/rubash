x=ab
{
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if [[ $x = b* ]]; then break; fi
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    (
      (
        x+=z
        printf '%s\n' "42:$?:$x"
        (( n % 2 ))
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
    trap - RETURN
    x+=a
  done
} 2>out
echo "fd:$?"
cat out
