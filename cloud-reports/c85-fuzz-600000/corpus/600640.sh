x=by
for ((i=1;i<=3;i++)); do
  for j in a b; do
    if [[ $x = b* ]]; then continue 2; fi
    (
      set -m
      (
        {
          v=$(
            (( n+=1 ))
            printf '<%s>\n' "5:$x:$1:$#" >&2
            false
          )
          echo "sub:$?:$v"
        } >>out 2>&1
        echo "fd:$?"
        cat out
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
    :
  done
done
