x=by
for i in 1 2 3; do
  for j in a b; do
    if [[ $x = b* ]]; then break 2; fi
    (
      set -m
      (
        {
          read -r v
          trap 'echo "EXIT:$?:$x"' EXIT
          (( n+=1 ))
          printf '<%s>\n' "57:$x:$v"
          echo "err:$x" >&2
        } &>out <<<"in-$x"
        echo "fd:$?"
        cat out
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
done
echo "end:$?:$x"
