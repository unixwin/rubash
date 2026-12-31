x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    (
      (
        v=$(
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          {
            read -r v
            (( n+=1 ))
            printf '<%s>\n' "94:$x:$1:$#" >&2
            :
          } &>out <<<"in-$x"
          echo "fd:$?"
          cat out
          trap - RETURN
        )
        echo "sub:$?:$v"
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
    if (( i > 1 )); then break 2; fi
    :
  done
done
