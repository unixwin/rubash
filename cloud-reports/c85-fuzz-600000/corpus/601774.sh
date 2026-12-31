x=by
(
  (
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    v=$(
      printf '<%s>\n' "26:$x:$i:$j"
      [[ $x = a* ]]
    )
    echo "sub:$?:$v"
    trap - RETURN
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
