x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    if (( i > 1 )); then continue 2; fi
    if ! false; then
      v=$(
        {
          read -r v
          trap 'echo "ERR:$?:$x" >&2' ERR
          printf '%s ' "54:$?:$x"
          [[ $x = a* ]]
          trap - ERR
        } 2>out <<<"in-$x"
        echo "fd:$?"
        cat out
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    x+=a
  done
done
