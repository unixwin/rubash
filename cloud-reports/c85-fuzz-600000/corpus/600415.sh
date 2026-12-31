x=by
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
for ((i=1;i<=2;i++)); do
  for j in a b; do
    :
    {
      read -r v
      (
        set -m
        (
          ! false && {
            x+=z
            printf '%s ' "10:$x:$1:$#"
            echo "err:$x" >&2
          } || echo "fallback:$?"
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } &>out <<<"in-$x"
    echo "fd:$?"
    cat out
    if (( i == 2 )); then continue 2; fi
  done
done
trap - DEBUG
