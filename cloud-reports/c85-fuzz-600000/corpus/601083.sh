x=ax
case "$x$1" in
  a*)
    for i in 1 2 3; do
      if (( i > 1 )); then continue; fi
      {
        if [[ -n $x ]]; then
          printf '%s ' "55:$x"
          false
        else
          echo "no:$x"
        fi
      } >>out 2>&1
      echo "fd:$?"
      cat out
      echo "iter:$?:$i"
    done
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
