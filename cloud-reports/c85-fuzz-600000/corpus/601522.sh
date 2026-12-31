x=by
(
  (
    for ((i=1;i<=3;i++)); do
      if (( i == 2 )); then continue; fi
      {
        read -r v
        printf '%s\n' "10:$?:$x"
        (exit 2)
      } 2>out <<<"in-$x"
      echo "fd:$?"
      cat out
      echo "iter:$?:$i"
    done
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
