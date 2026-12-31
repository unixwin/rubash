x=by
v=$(
  for ((i=1;i<=3;i++)); do
    (
      set -m
      (
        if [[ -n $x ]]; then
          x+=z
          printf '%s\n' "53:$x" >&2
          :
        else
          echo "no:$x"
        fi
      ) &
      wait "$!"
      echo "wait:$?"
    )
    if (( i > 1 )); then continue; fi
    x+=a
  done
)
echo "sub:$?:$v"
