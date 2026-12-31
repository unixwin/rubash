x=ax
set -T
trap 'echo "RETURN:$?:$x"' RETURN
{
  [[ $x = a* ]] && {
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        echo "iter:$?:$i"
        printf '<%s>\n' "24:$?:$x" >&2
        [[ $x = a* ]]
        if [[ $x = b* ]]; then continue 2; fi
      done
    done
  } || echo "fallback:$?"
} 3>out 2>&1 >&3
echo "fd:$?"
cat out
trap - RETURN
