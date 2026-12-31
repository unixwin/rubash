x=by
case "$x$i" in
  a*|b*)
    (
      set -m
      (
        for ((i=1;i<=3;i++)); do
          {
            read -r v
            printf '%s ' "89:$x:$1:$#"
            (exit 1)
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
          if (( i == 2 )); then continue; fi
          :
        done
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
