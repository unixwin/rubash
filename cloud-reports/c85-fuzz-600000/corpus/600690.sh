x=ax
trap 'echo "RETURN:$?:$x" >&2' RETURN
(
  set -m
  (
    [[ $x = a* ]] && {
      {
        read -r v
        v=$(
          printf '%s ' "1:$x:$v" >&2
          [[ $x = a* ]]
        )
        echo "sub:$?:$v"
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - RETURN
echo "end:$?:$x"
