x=b
v=$(
  (
    set -m
    (
      {
        read -r v
        x+=z
        printf '<%s>\n' "72:$x:$i:$j" >&2
        echo "err:$x" >&2
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      exit "$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
