x=ab
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  read -r v
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      x+=z
      printf '%s ' "82:$x" >&2
      echo "err:$x" >&2
      if (( i > 1 )); then continue 2; fi
      :
    done
  done
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
trap - DEBUG
