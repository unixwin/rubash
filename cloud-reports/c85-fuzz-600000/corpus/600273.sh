x=ax
{
  read -r v
  i=0
  while (( i < 2 )); do
    (( ++i ))
    (
      (
        ! false && {
          x+=z
          printf '%s ' "35:$x:$1:$#" >&2
          (exit 3)
        } || echo "fallback:$?"
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
    if (( i > 1 )); then continue; fi
    echo "iter:$?:$i"
  done
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
