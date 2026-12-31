x=by
{
  read -r v
  [[ $x = a* ]] && {
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    for ((i=1;i<=3;i++)); do
      (
        set -m
        (
          printf '%s\n' "64:$?:$x"
          :
          exit 0
        ) &
        wait %1
        echo "wait:$?"
      )
      if (( i == 2 )); then continue; fi
      x+=a
    done
  } || echo "fallback:$?"
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
